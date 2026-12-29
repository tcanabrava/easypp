"""Embedded adapter for project generators, also shipped with CMake exports."""
import hashlib
import json
from pathlib import Path
import re
import runpy
import sys
import types


class Options(dict):
    """The selected options of easypp.conf, as in options["ui"] == "gtk"."""

    def __missing__(self, name):
        names = ", ".join(self) or "none"
        raise KeyError(f"easypp.conf has no option {name!r}. It declares: {names}")


def run_hook(state, script, *args):
    # The plan has no job, so its state comes directly.
    text = state if state.startswith("{") else Path(state).read_text(encoding="utf-8")
    state = json.loads(text)
    rules = {}

    def generate(pattern, output, *, component=None):
        def register(callback):
            name = callback.__name__
            if name in rules:
                raise ValueError(f"duplicate generator function: {name}")
            rules[name] = (Path(pattern), output, component, callback)
            return callback

        return register

    # Preserve the script's arguments and sibling imports for manual hooks.
    sys.argv = [script, *args]
    sys.path[0] = str(Path(script).resolve().parent)
    module = types.ModuleType("easypp")
    decorates = False

    def attribute(name):
        nonlocal decorates
        if name != "generate":
            raise AttributeError(f"module 'easypp' has no attribute {name!r}")
        decorates = True
        return generate

    module.__getattr__ = attribute
    module.options = Options(state.get("options", {}))
    # A star import takes only existing attributes without this list.
    module.__all__ = ["generate", "options"]
    sys.modules["easypp"] = module
    runpy.run_path(script, run_name="__main__")
    # A manual hook has printed its own plan. A decorated one can have no
    # function for the selected options.
    if not decorates:
        return

    if args[0] == "plan":
        jobs, directories = [], set()
        for name, (pattern, output, component, _) in rules.items():
            directory = pattern.parent
            if any(c in str(directory) for c in "*?[") or "**" in pattern.name:
                raise ValueError(f"only the filename may contain wildcards: {pattern}")
            directories.add(str(directory))
            for source in sorted(directory.glob(pattern.name)):
                if not source.is_file():
                    continue
                key = source.stem
                if not re.fullmatch(r"[a-zA-Z0-9_-]{1,100}", key):
                    key = hashlib.sha256(source.as_posix().encode()).hexdigest()[:16]
                jobs.append(dict(name=f"{name}-{key}", component=str(component or directory),
                                 inputs=[str(source)], outputs=[output.format(stem=source.stem)]))
        print(json.dumps(dict(jobs=jobs, plan_inputs=sorted(directories))))
    else:
        # Use the validated job instead of scanning the directory for each file.
        _, name, directory, _ = args
        job = state
        if "jobs" in job:  # CMake stores one snapshot for the whole project.
            job = next(item for item in job["jobs"] if item["name"] == name)
        callback = rules[name.partition("-")[0]][3]
        callback(Path(job["inputs"][0]), Path(directory) / job["outputs"][0])


if __name__ == "__main__" and sys.argv[1] == "hook":
    run_hook(*sys.argv[2:])
    sys.exit(0)
