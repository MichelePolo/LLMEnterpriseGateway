#!/usr/bin/env python3
"""A throwaway QEMU VM for the agent test of the installation guide (phase 7.5, step 8).

The VM is a clean Ubuntu 24.04 with two users and nothing else installed:
- `agente`, without sudo, where the coding agent works (Claude Code is preinstalled, and
  with `create --codex` also Codex: Node and Codex in ~/.local, pinned and checked, plus the
  AppArmor profile its `bwrap` needs on Ubuntu, docs/clients.md);
- `persona`, with sudo, for what the guide asks the person to do: install Docker, add
  `agente` to the `docker` group, create /opt/lgw.

From the guest the host is 10.0.2.2, with no IPv6, and a firewall in the guest lets
through only Ollama's port, so the agent can use the host's Ollama and nothing else the
host serves on its loopback; `create` proves it before calling the VM ready. It guards
against mistakes, not against a hostile agent: with the `docker` group the agent is root
in the guest. The only host-side closure of QEMU's user networking, `restrict=on`, would
also cut the Internet the agent needs. The SSH port and the public URL's port are forwarded from the host's
127.0.0.1, so the console opens in the host's browser at the same URL as in the guest.

    python3 deploy/vm/agent_vm.py create             # --codex for Codex too
    python3 deploy/vm/agent_vm.py ssh agente
    python3 deploy/vm/agent_vm.py ssh persona -- sudo docker ps
    python3 deploy/vm/agent_vm.py status
    python3 deploy/vm/agent_vm.py destroy

The base image is downloaded once into ~/.cache/lgw-agent-vm and checked against its
pinned SHA-256; each VM lives in ~/.local/state/lgw-agent-vm/<name>, with its own disk
overlay and SSH key, and `destroy` removes all of it. Only the standard library.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

IMAGE_SERIAL = "20261213"
IMAGE_FILE = "ubuntu-24.04-server-cloudimg-amd64.img"
IMAGE_URL = (
    f"https://cloud-images.ubuntu.com/releases/24.04/release-{IMAGE_SERIAL}/{IMAGE_FILE}"
)
IMAGE_SHA256 = "ce8aacfc51dca2628edf87901336f21d0443bb9961d8523e727f33d76c2c77e2"

CACHE = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "lgw-agent-vm"
STATE = (
    Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local" / "state")
    / "lgw-agent-vm"
)

# `create --codex`: Node (the LTS, checked against its pinned SHA-256) and Codex from npm,
# both in agente's ~/.local, without sudo, as the 7.7 test did.
NODE_VERSION = "v26.15.1"
NODE_FILE = f"node-{NODE_VERSION}-linux-x64.tar.xz"
NODE_URL = f"https://nodejs.org/dist/{NODE_VERSION}/{NODE_FILE}"
NODE_SHA256 = "382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae"
CODEX_VERSION = "0.180.0"

# Ubuntu 24.04 restricts unprivileged user namespaces, and Codex's own `bwrap` has no
# AppArmor profile: every command of the model would fail. The narrowest remedy gives user
# namespaces to that `bwrap` only (docs/clients.md, "Codex su Ubuntu 23.10 e successive").
CODEX_APPARMOR = """\
set -e
bwrap=$(find /home/agente/.local/lib/node_modules/@openai/codex -path '*/codex-resources/bwrap' -type f | head -n 1)
test -n "$bwrap"
printf 'abi <abi/4.0>,\\ninclude <tunables/global>\\n\\nprofile codex-bwrap %s flags=(unconfined) {\\n  userns,\\n}\\n' "$bwrap" > /etc/apparmor.d/codex-bwrap
apparmor_parser -r /etc/apparmor.d/codex-bwrap
"""

USERS = ("agente", "persona")
# What the guest sees of the host in QEMU's user networking (slirp).
HOST = "10.0.2.2"
OLLAMA_PORT = 11434
READY_TIMEOUT = 900
ATTEMPT_TIMEOUT = 120

FIREWALL = f"""\
# Written by agent_vm.py. From the guest the host answers only on Ollama's port (and to
# DHCP): the other services on the host's loopback stay out of the agent's reach.
table inet lgw_vm
delete table inet lgw_vm
table inet lgw_vm {{
  chain output {{
    type filter hook output priority filter; policy accept;
    ct state established,related accept
    ip daddr {HOST} tcp dport {OLLAMA_PORT} accept
    ip daddr {HOST} udp dport 67 accept
    ip daddr {HOST} drop
  }}
  chain forward {{
    type filter hook forward priority filter; policy accept;
    ct state established,related accept
    ip daddr {HOST} tcp dport {OLLAMA_PORT} accept
    ip daddr {HOST} drop
  }}
}}
"""

FIREWALL_UNIT = """\
[Unit]
Description=Firewall of the agent test VM: of the host, only Ollama
Before=network-pre.target docker.service
Wants=network-pre.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/sbin/nft -f /etc/lgw-vm.nft

[Install]
WantedBy=multi-user.target
"""


class Failure(Exception):
    """A message for the person running the script."""


def say(message: str) -> None:
    print(message, flush=True)


def vm_dir(name: str) -> Path:
    if not name or not name.replace("-", "").isalnum():
        raise Failure(f"Nome della VM non valido: {name!r}.")
    return STATE / name


def load(vm: Path) -> dict:
    try:
        return json.loads((vm / "vm.json").read_text())
    except FileNotFoundError:
        raise Failure(f"La VM {vm.name} non esiste: prima `create`.") from None


def pid_of(vm: Path) -> int | None:
    """The QEMU process of this VM, if it is running: the pid must still be QEMU on our disk."""
    try:
        pid = int((vm / "qemu.pid").read_text().strip())
        cmdline = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
    except (FileNotFoundError, ValueError, ProcessLookupError):
        return None
    disk = str(vm / "disk.qcow2").encode()
    return pid if any(disk in arg for arg in cmdline) else None


def port_free(port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            sock.bind(("127.0.0.1", port))
        except OSError:
            return False
    return True


def base_image() -> Path:
    """The pinned cloud image, downloaded once and checked at every use."""
    CACHE.mkdir(parents=True, exist_ok=True)
    image = CACHE / f"{IMAGE_SERIAL}-{IMAGE_FILE}"
    if not image.exists():
        say(f"Scarico {IMAGE_URL} ...")
        part = image.with_suffix(".part")
        with urllib.request.urlopen(IMAGE_URL, timeout=60) as response, part.open("wb") as out:
            shutil.copyfileobj(response, out, 1 << 20)
        part.rename(image)
    digest = hashlib.sha256()
    with image.open("rb") as data:
        for chunk in iter(lambda: data.read(1 << 20), b""):
            digest.update(chunk)
    if digest.hexdigest() != IMAGE_SHA256:
        image.unlink()
        raise Failure(f"Il checksum di {IMAGE_FILE} non corrisponde: file cancellato, riprova.")
    return image


def codex_install() -> list[list[str]]:
    """The cloud-init commands that install Codex for `agente`; any failure fails cloud-init."""
    as_agente = lambda script: ["runuser", "-l", "agente", "-c", "set -e; " + script]
    archive = f"/tmp/{NODE_FILE}"
    top = NODE_FILE.removesuffix(".tar.xz")
    return [
        as_agente(
            f"curl -fsSL {NODE_URL} -o {archive}; "
            f"echo '{NODE_SHA256}  {archive}' | sha256sum -c --quiet -; "
            f"mkdir -p ~/.local; "
            f"tar -xJf {archive} -C ~/.local --strip-components=1 "
            f"{top}/bin {top}/include {top}/lib {top}/share; "
            f"rm {archive}"
        ),
        as_agente(
            'export PATH="$HOME/.local/bin:$PATH"; '
            f"npm install -g --prefix ~/.local --no-fund --no-audit @openai/codex@{CODEX_VERSION}"
        ),
        ["sh", "-c", CODEX_APPARMOR],
    ]


def user_data(public_key: str, codex: bool = False) -> str:
    """cloud-init's configuration. JSON is YAML, so no YAML library and no quoting rules."""
    users = [
        {
            "name": "persona",
            "gecos": "The person, with sudo, for the steps the guide asks of the person",
            "groups": ["sudo"],
            "sudo": "ALL=(ALL) NOPASSWD:ALL",
            "shell": "/bin/bash",
            "lock_passwd": True,
            "ssh_authorized_keys": [public_key],
        },
        {
            "name": "agente",
            "gecos": "The coding agent, without sudo",
            "shell": "/bin/bash",
            "lock_passwd": True,
            "ssh_authorized_keys": [public_key],
        },
    ]
    config = {
        "hostname": "lgw-agent",
        "users": users,
        "ssh_pwauth": False,
        "package_update": True,
        # Node needs libatomic, missing from the cloud image.
        "packages": ["nftables", *(["libatomic1"] if codex else [])],
        "write_files": [
            {"path": "/etc/lgw-vm.nft", "content": FIREWALL, "permissions": "0644"},
            {
                "path": "/etc/systemd/system/lgw-vm-firewall.service",
                "content": FIREWALL_UNIT,
                "permissions": "0644",
            },
        ],
        "runcmd": [
            # No apt run of its own in the middle of the test, when the person installs Docker.
            ["systemctl", "disable", "--now", "apt-daily.timer", "apt-daily-upgrade.timer"],
            ["systemctl", "daemon-reload"],
            ["systemctl", "enable", "--now", "lgw-vm-firewall.service"],
            ["runuser", "-l", "agente", "-c", "curl -fsSL https://claude.ai/install.sh | bash"],
            *(codex_install() if codex else []),
        ],
    }
    return "#cloud-config\n" + json.dumps(config, indent=2) + "\n"


def seed_iso(vm: Path, public_key: str, codex: bool = False) -> Path:
    """The NoCloud seed: a small ISO labelled `cidata` with user-data and meta-data."""
    seed = vm / "seed.iso"
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / "user-data").write_text(user_data(public_key, codex))
        (Path(tmp) / "meta-data").write_text(
            f"instance-id: lgw-agent-{secrets.token_hex(4)}\nlocal-hostname: lgw-agent\n"
        )
        subprocess.run(
            ["genisoimage", "-quiet", "-output", str(seed), "-volid", "cidata",
             "-joliet", "-rock", "user-data", "meta-data"],
            cwd=tmp, check=True,
        )
    return seed


def ssh_command(vm: Path, user: str, tty: bool = False) -> list[str]:
    port = load(vm)["ssh_port"]
    return [
        "ssh", "-i", str(vm / "id_ed25519"), "-p", str(port),
        "-o", "IdentitiesOnly=yes",
        "-o", f"UserKnownHostsFile={vm / 'known_hosts'}",
        "-o", "StrictHostKeyChecking=accept-new",
        "-o", "LogLevel=ERROR",
        "-o", "ConnectTimeout=5",
        # A connection opened while cloud-init restarts sshd can hang for good: drop it.
        "-o", "ServerAliveInterval=5",
        "-o", "ServerAliveCountMax=3",
        *(["-t"] if tty else []),
        f"{user}@127.0.0.1",
    ]


def remote(vm: Path, user: str, command: str, timeout: int = 60) -> subprocess.CompletedProcess:
    return subprocess.run(
        [*ssh_command(vm, user), command],
        capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL,
    )


def wait_ready(vm: Path) -> None:
    """Until SSH answers and cloud-init has finished, Claude Code included."""
    deadline = time.monotonic() + READY_TIMEOUT
    finished = None
    while time.monotonic() < deadline:
        if pid_of(vm) is None:
            raise Failure(f"QEMU si è fermato: guarda {vm / 'serial.log'}.")
        # cloud-init done on the console and still no SSH: the users were not created.
        if finished is None and b" finished at " in (vm / "serial.log").read_bytes():
            finished = time.monotonic()
        if finished is not None and time.monotonic() - finished > 60:
            raise Failure(f"cloud-init è finito ma SSH non entra: guarda {vm / 'serial.log'}.")
        try:
            done = remote(vm, "persona", "cloud-init status --wait", timeout=ATTEMPT_TIMEOUT)
        except subprocess.TimeoutExpired:
            continue
        # 0 done, 2 done with warnings, 1 failed; 255 is ssh's own, while the VM boots.
        if done.returncode == 2:
            say("cloud-init è finito con avvisi: `ssh persona -- cloud-init status --long`.")
        if done.returncode in (0, 2):
            return
        if done.returncode == 1:
            raise Failure("cloud-init è fallito: `ssh persona -- cloud-init status --long`.")
        time.sleep(5)
    raise Failure(f"La VM non è pronta dopo {READY_TIMEOUT} secondi: guarda {vm / 'serial.log'}.")


def check_isolation(vm: Path) -> None:
    """The firewall works: a port opened now on the host's loopback is out of the VM's reach.

    It guards against mistakes, not against a hostile agent: with the `docker` group the
    agent is root in the VM, and could remove it.
    """
    keep = "La VM resta accesa per la diagnosi; `destroy` la toglie."
    table = remote(vm, "persona", "sudo nft list table inet lgw_vm")
    if table.returncode != 0 or f"ip daddr {HOST} drop" not in table.stdout:
        raise Failure(f"Il firewall della VM non è caricato. {keep}")
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        port = listener.getsockname()[1]
        for host in (HOST, "fec0::2"):
            probe = remote(vm, "agente", f"timeout 5 bash -c 'exec 3<>/dev/tcp/{host}/{port}'")
            # Blocked means 124 (timeout: the packet was dropped) or 1 (no route, refused).
            # Anything else, ssh's 255 included, proves nothing: fail closed.
            if probe.returncode == 0:
                raise Failure(
                    f"Dalla VM si raggiunge il loopback del PC ({host}): il firewall non "
                    f"funziona. {keep}"
                )
            if probe.returncode not in (1, 124):
                raise Failure(
                    f"Non riesco a verificare l'isolamento verso {host} "
                    f"(uscita {probe.returncode}). {keep}"
                )


def create(args: argparse.Namespace) -> None:
    vm = vm_dir(args.name)
    if vm.exists():
        raise Failure(f"La VM {args.name} esiste già: prima `destroy`.")
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise Failure("/dev/kvm non è usabile: serve l'utente nel gruppo `kvm`.")
    for tool in ("qemu-system-x86_64", "qemu-img", "genisoimage", "ssh", "ssh-keygen"):
        if shutil.which(tool) is None:
            raise Failure(f"Manca `{tool}` sull'host.")
    ports = [args.ssh_port, *args.forward]
    if len(set(ports)) != len(ports):
        raise Failure("Le porte devono essere tutte diverse.")
    busy = [port for port in ports if not port_free(port)]
    if busy:
        raise Failure(f"Porte già in uso sull'host: {', '.join(map(str, busy))}.")

    image = base_image()
    # On a failure from here on the VM stays, for the diagnosis: `destroy` removes it.
    vm.mkdir(parents=True, mode=0o700)
    subprocess.run(
        ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", f"lgw-agent-vm-{args.name}",
         "-f", str(vm / "id_ed25519")],
        check=True,
    )
    subprocess.run(
        ["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", str(image),
         str(vm / "disk.qcow2"), f"{args.disk}G"],
        check=True,
    )
    seed = seed_iso(vm, (vm / "id_ed25519.pub").read_text().strip(), args.codex)
    (vm / "vm.json").write_text(
        json.dumps({"ssh_port": args.ssh_port, "forward": args.forward}) + "\n"
    )
    forwards = "".join(
        f",hostfwd=tcp:127.0.0.1:{port}-:{port}" for port in args.forward
    )
    subprocess.run(
        ["qemu-system-x86_64", "-name", f"lgw-agent-{args.name}",
         "-machine", "q35,accel=kvm", "-cpu", "host",
         "-smp", str(args.cpus), "-m", str(args.memory),
         "-drive", f"file={vm / 'disk.qcow2'},if=virtio,format=qcow2",
         "-drive", f"file={seed},if=virtio,format=raw,readonly=on",
         # No IPv6: the host would also be fec0::2, which the firewall does not cover.
         "-netdev",
         f"user,id=net0,ipv6=off,hostfwd=tcp:127.0.0.1:{args.ssh_port}-:22{forwards}",
         "-device", "virtio-net-pci,netdev=net0",
         "-display", "none", "-serial", f"file:{vm / 'serial.log'}",
         "-pidfile", str(vm / "qemu.pid"), "-daemonize"],
        check=True,
    )
    say(f"VM {args.name} avviata, aspetto cloud-init (qualche minuto) ...")
    wait_ready(vm)
    check_isolation(vm)
    claude = remote(vm, "agente", "bash -lc 'claude --version'")
    ollama = remote(vm, "agente", f"curl -s -m 5 http://{HOST}:{OLLAMA_PORT}/api/version")
    me = Path(sys.argv[0])
    say(f"Pronta. Claude Code per `agente`: {claude.stdout.strip() or 'non trovato'}.")
    if args.codex:
        codex = remote(vm, "agente", "bash -lc 'codex --version'")
        sandbox = remote(vm, "agente", "bash -lc 'codex sandbox -- true'")
        say(
            f"  Codex per `agente`: {codex.stdout.strip() or 'non trovato'}, sandbox "
            + ("funzionante" if sandbox.returncode == 0 else f"in errore: {sandbox.stderr.strip()}")
            + ". Il login lo fa la persona, nella VM: `codex login --device-auth`."
        )
    say(f"  agente:  python3 {me} ssh agente")
    say(f"  persona: python3 {me} ssh persona")
    for port in args.forward:
        say(f"  porta {port}: http://127.0.0.1:{port} sull'host e nella VM")
    say(
        f"  Ollama dell'host, dalla VM: http://{HOST}:{OLLAMA_PORT} "
        f"({ollama.stdout.strip() or 'non risponde: è acceso sul PC?'})"
    )


def stop(vm: Path) -> None:
    pid = pid_of(vm)
    if pid is None:
        return
    os.kill(pid, signal.SIGTERM)
    for _ in range(50):
        if pid_of(vm) is None:
            return
        time.sleep(0.2)
    os.kill(pid, signal.SIGKILL)


def destroy(args: argparse.Namespace) -> None:
    vm = vm_dir(args.name)
    if not vm.exists():
        say(f"La VM {args.name} non c'è.")
        return
    stop(vm)
    shutil.rmtree(vm)
    say(f"VM {args.name} spenta e cancellata, con disco e chiave.")


def status(args: argparse.Namespace) -> None:
    vm = vm_dir(args.name)
    config = load(vm)
    pid = pid_of(vm)
    say(f"VM {args.name}: {'accesa (pid ' + str(pid) + ')' if pid else 'spenta'}")
    say(f"  SSH: 127.0.0.1:{config['ssh_port']}")
    for port in config["forward"]:
        say(f"  porta {port}: http://127.0.0.1:{port}")
    if pid:
        init = remote(vm, "persona", "cloud-init status")
        say(f"  cloud-init: {init.stdout.strip() or init.stderr.strip()}")


def ssh(args: argparse.Namespace) -> None:
    vm = vm_dir(args.name)
    if pid_of(vm) is None:
        raise Failure(f"La VM {args.name} non è accesa.")
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    os.execvp("ssh", [*ssh_command(vm, args.user, tty=not command), *command])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--name", default="lgw", help="nome della VM (default: lgw)")
    sub = parser.add_subparsers(dest="action", required=True)

    new = sub.add_parser("create", help="crea e avvia la VM, e aspetta che sia pronta")
    new.add_argument("--ssh-port", type=int, default=2222)
    new.add_argument(
        "--forward", type=int, action="append",
        help="porta inoltrata da 127.0.0.1 dell'host alla stessa porta della VM "
        "(ripetibile; default: 18080, per l'URL pubblico http://127.0.0.1:18080)",
    )
    new.add_argument(
        "--codex", action="store_true",
        help=f"anche Codex {CODEX_VERSION} per `agente`, con Node {NODE_VERSION} e il "
        "profilo AppArmor per il suo bwrap",
    )
    new.add_argument("--cpus", type=int, default=4)
    new.add_argument("--memory", type=int, default=8192, help="MiB")
    new.add_argument("--disk", type=int, default=40, help="GiB")
    new.set_defaults(run=create)

    sub.add_parser("status", help="stato della VM").set_defaults(run=status)
    sub.add_parser("destroy", help="spegne la VM e cancella tutto").set_defaults(run=destroy)

    shell = sub.add_parser("ssh", help="una shell nella VM, o un comando dopo --")
    shell.add_argument("user", choices=USERS)
    shell.add_argument("command", nargs=argparse.REMAINDER)
    shell.set_defaults(run=ssh)

    args = parser.parse_args()
    if getattr(args, "forward", None) is None and args.action == "create":
        args.forward = [18080]
    try:
        args.run(args)
    except Failure as failure:
        print(failure, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
