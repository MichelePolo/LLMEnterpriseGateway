# Written by lgw client (docs/spec/lgw.md): rerun `lgw client aider` to change it.
"""Makes Aider offer the gateway's models, and only those, in /model and /models.

Aider lists the models litellm knows and has no option for it. Python loads this file by
its name from PYTHONPATH, which the launcher sets for Aider alone: the first thing it does
is to take its folder out of there, so the programs Aider starts do not get it. If a new
version of Aider has other names inside, Aider starts with its own list.
"""
import importlib.util
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def leave_the_environment():
    rest = [p for p in os.environ.get("PYTHONPATH", "").split(os.pathsep) if p and p != HERE]
    if rest:
        os.environ["PYTHONPATH"] = os.pathsep.join(rest)
    else:
        os.environ.pop("PYTHONPATH", None)


def gateway_models():
    with open(os.path.join(HERE, "metadata.json"), encoding="utf-8") as f:
        return [name.removeprefix("openai/") for name in json.load(f)]


def patch_models(module):
    names = gateway_models()
    # `/model <name>` and `--model <name>` work without the `openai/` of litellm, and
    # Aider's own short names, which lead to a vendor, are gone.
    module.MODEL_ALIASES.clear()
    module.MODEL_ALIASES.update({name: "openai/" + name for name in names})

    def matching(search):
        return [name for name in names if search.lower() in name.lower()]

    module.fuzzy_match_models = matching


def patch_commands(module):
    module.Commands.completions_model = lambda self: gateway_models()


PATCHES = {"aider.models": patch_models, "aider.commands": patch_commands}


class Finder:
    """Lets Python find the two modules as usual, and patches them once loaded."""

    def find_spec(self, name, path=None, target=None):
        patch = PATCHES.pop(name, None)
        if patch is None:
            return None
        spec = importlib.util.find_spec(name)
        if spec is None or spec.loader is None:
            return None
        load = spec.loader.exec_module

        def exec_module(module):
            load(module)
            try:
                patch(module)
            except Exception as error:
                print(f"aider-gw: Aider mostra il suo elenco di modelli ({error!r})", file=sys.stderr)

        spec.loader.exec_module = exec_module
        return spec


leave_the_environment()
sys.meta_path.insert(0, Finder())
