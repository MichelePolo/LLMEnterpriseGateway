"""An application for `lgw confine` (docs/applications.md, ADR-0055).

It asks the gateway for one answer, declaring that the data must stay in house (the
`local` constraint of ADR-0054). When the gateway does not answer, it can fall back on a
provider directly: that fallback is the mistake the proof is there to find. With
FALLBACK_BASE_URL set, `lgw confine --gateway-unavailable` sees the attempt, names the
provider and its port, and fails with 7; without it, the proof passes and the application
just fails.

Standard library only, so that it runs in a bare Python image: inside the proof there is
no way to a package registry.

Environment:
- OPENAI_BASE_URL, OPENAI_API_KEY: the gateway and the key, as `lgw confine` gives them
  with `{gateway}/v1` and `{key}`;
- MODEL: the logical model of the gateway;
- FALLBACK_BASE_URL, FALLBACK_API_KEY: optional, the provider to fall back on.

Exit code: 0 with an answer, 1 without.
"""
import json
import os
import sys
import urllib.request


def ask(base_url: str, key: str, model: str, headers: dict[str, str]) -> str:
    """One Chat Completions request; the text of the answer."""
    body = json.dumps({
        "model": model,
        "max_tokens": 20,
        "messages": [{"role": "user", "content": "Rispondi solo: ok"}],
    }).encode()
    request = urllib.request.Request(
        f"{base_url.rstrip('/')}/chat/completions", data=body, method="POST",
        headers={"Content-Type": "application/json", "Authorization": f"Bearer {key}",
                 **headers})
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.load(response)["choices"][0]["message"]["content"]


def main() -> int:
    model = os.environ["MODEL"]
    try:
        # The gateway refuses the request rather than send the data out of the house.
        answer = ask(os.environ["OPENAI_BASE_URL"], os.environ["OPENAI_API_KEY"], model,
                     {"x-gateway-constraints": "local"})
    except OSError as e:  # URLError, HTTPError and a closed connection are all OSError
        fallback = os.environ.get("FALLBACK_BASE_URL")
        if not fallback:
            print(f"the gateway does not answer ({e}), and there is no fallback",
                  file=sys.stderr)
            return 1
        # The mistake: the same data goes to a provider, around the gateway.
        print(f"the gateway does not answer ({e}): falling back on {fallback}",
              file=sys.stderr)
        try:
            answer = ask(fallback, os.environ.get("FALLBACK_API_KEY", ""), model, {})
        except OSError as e:
            print(f"the fallback does not answer either ({e})", file=sys.stderr)
            return 1
    print(answer)
    return 0


if __name__ == "__main__":
    sys.exit(main())
