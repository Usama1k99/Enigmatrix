import os

import utils
from ..registry import Arg, Flag, command


@command("cwd", aliases=["getcwd", "pwd"], category="general", summary="Show the current folder")
def cwd_cmd(ctx, a):
    ctx.out.spans([("Current folder  ", "muted"), (ctx.session.cwd, "path")])


@command("cd", category="general", summary="Change the current folder",
         args=[Arg("path", kind="path", flag=False, help="Folder, \"..\", \"~\" or \"-\" (previous)")],
         examples=("cd ..", "cd \"C:\\My Files\"", "cd -"))
def cd_cmd(ctx, a):
    try:
        full = ctx.session.change_dir(a.path)
    except ValueError as e:
        ctx.out.error(str(e))
        return
    ctx.out.spans([("Now in  ", "muted"), (full, "path")])


@command("tree", category="general", summary="Show a folder's structure",
         args=[Arg("path", required=False, kind="path", flag=False, help="Folder (default: current)")],
         flags=[Flag("depth", value="n", kind="int", help="How many levels deep (default 3)")],
         examples=("tree", "tree src --depth 2"))
def tree_cmd(ctx, a):
    depth = a.get("depth") or 3
    depth = depth if depth >= 1 else 3
    full = ctx.session.resolve(a.get("path") or ".")
    if not os.path.exists(full):
        ctx.out.error(f"No such path: \"{a.get('path')}\"")
        return
    ctx.out.spans([("Tree of  ", "muted"), (full, "path")])
    for line in utils.generate_tree(full, depth=depth):
        is_dir = "📂" in line
        line = line.replace("📂 ", "").replace("📄 ", "")
        ctx.out.line(line, "path" if is_dir else "plain")
