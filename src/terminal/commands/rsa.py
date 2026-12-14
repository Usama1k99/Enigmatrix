import os

from app.services import ServiceError
from ..parser import ParseError
from ..registry import Arg, Flag, command
from ..runner import Confirm, RunJob

SUBCOMMANDS = ("list", "use", "new", "dir", "show")


def list_keys(ctx):
    app, out = ctx.app, ctx.out
    if not app.rsa.directory_ok():
        out.muted('No RSA folder yet. Set one with "rsa dir <folder>".')
        return
    out.spans([("RSA folder  ", "muted"), (app.rsa.directory, "path")])
    keys = app.rsa.keys()
    if not keys:
        out.muted('No keys in this folder. Create a pair with "rsa new <name>".')
        return
    for i, k in enumerate(keys, 1):
        selected = k.filename == app.rsa_file
        out.spans([(f"  {i}. ", "dim"), (f"{k.tag}  ", "lamp" if k.kind == "public" else "muted"),
                   (k.filename, "plain"), ("   selected" if selected else "", "success")])


def generate(ctx, name):
    app = ctx.app
    if not app.rsa.directory:
        raise ServiceError('Choose a folder for RSA keys first: "rsa dir <folder>".', "rsa")
    fn = app.rsa.generate_job(name)
    if app.rsa.pair_exists(name):
        yield Confirm(f"A key pair called \"{name}\" already exists. Replace it?")
    ctx.out.muted("Generating a 4096-bit RSA key pair…")
    ok, _ = yield RunJob(fn, label=f"RSA pair {name}", kind="rsa", tracks_progress=False)
    if ok:
        app.refresh_rsa()
        ctx.out.success(f"Created {name}_public.pem and {name}_private.pem")


def use(ctx, name):
    key = ctx.app.rsa.find(name)
    if key is None:
        ctx.out.error(f"No key called \"{name}\" in your RSA folder.")
        return
    ctx.app.select_rsa(key.filename)
    ctx.out.line(f"Using {key.filename} ({key.kind or 'unknown'} key).")


def set_dir(ctx, path):
    full = ctx.app.set_rsa_directory(ctx.session.resolve(path))
    ctx.out.spans([("RSA folder set to  ", "muted"), (full, "path")])
    list_keys(ctx)


@command("rsa-key", aliases=["rsa"], category="utility", summary="Create, list and choose RSA keys",
         args=[Arg("action", required=False, flag=False, choices=SUBCOMMANDS, help="list, use, new or dir"),
               Arg("value", required=False, flag=False, help="Key name or folder")],
         flags=[Flag("generate", value="name", help="Create a key pair (same as \"new\")"),
                Flag("setdir", value="folder", kind="path", help="Set the RSA folder (same as \"dir\")"),
                Flag("set", value="file", help="Choose a key (same as \"use\")"),
                Flag("show", help="List the folder's keys (same as \"list\")")],
         details="Public keys encrypt, private keys decrypt.",
         examples=("rsa list", "rsa dir \"C:\\My Keys\"", "rsa new work", "rsa use work_public.pem"))
def rsa_cmd(ctx, a):
    action, value = a.get("action"), a.get("value")
    if a.get("generate"):
        action, value = "new", a.get("generate")
    elif a.get("setdir"):
        action, value = "dir", a.get("setdir")
    elif a.get("set"):
        action, value = "use", a.get("set")
    elif a.get("show"):
        action = "list"
    if action in (None, "list", "show"):
        list_keys(ctx)
        return
    if not value:
        raise ParseError(f"rsa {action} needs a {'folder' if action == 'dir' else 'name'}",
                         f"usage: rsa {action} <{'folder' if action == 'dir' else 'name'}>")
    if action == "dir":
        set_dir(ctx, value)
    elif action == "use":
        use(ctx, value)
    elif action == "new":
        return generate(ctx, value)
