import os

from app.services import NeedsBenchmark
from ..registry import Arg, Flag, command
from ..runner import Confirm, RunJob

YES = Flag("yes", aliases=("y",), help="Skip the confirmation")


def offer_benchmark(ctx, cores):
    """Sub-generator: run the missing benchmark, return True if it worked."""
    ctx.out.line(f"There's no benchmark for {cores} cores yet. Enigmatrix needs one to estimate times.")
    yield Confirm("Run it now? It takes about 20 seconds.")
    ncores, fn = ctx.app.bench.job(cores)
    ctx.out.muted(f"Running benchmark with {ncores} cores…")
    ok, _ = yield RunJob(fn, label=f"Benchmark ({ncores} cores)", kind="benchmark")
    return ok


def _plan(ctx, op, a, rsa):
    inp = ctx.session.resolve(a.input)
    out = ctx.session.resolve(a.output)
    if op == "encrypt":
        return ctx.app.crypto.plan_encrypt(inp, out, a.get("key"), rsa)
    return ctx.app.crypto.plan_decrypt(inp, out, a.get("key"), rsa)


def run_crypto(ctx, op, a, rsa=None):
    try:
        plan = _plan(ctx, op, a, rsa)
    except NeedsBenchmark as e:
        ok = yield from offer_benchmark(ctx, e.cores)
        if not ok:
            return
        plan = _plan(ctx, op, a, rsa)
    if not a.get("yes"):
        rows = plan.summary_rows()
        if os.path.exists(plan.output):
            rows.append(("Note", "the output file already exists and will be replaced"))
        yield Confirm(f"{plan.verb} this file?", rows)
    ctx.out.muted(f"{'Encrypting' if op == 'encrypt' else 'Decrypting'}…")
    ok, _ = yield RunJob(ctx.app.crypto.job(plan), label=f"{plan.verb} {os.path.basename(plan.input)}", kind=op)
    if ok:
        ctx.out.spans([(f"{plan.past}  ", "success"), (plan.output, "path")])


@command("encrypt", aliases=["enc"], category="encryption", summary="Encrypt a file",
         args=[
             Arg("input", kind="path", help="File to encrypt"),
             Arg("output", kind="path", help="Where to save the encrypted file"),
             Arg("key", secret=True, help="Your key (kept out of history)"),
             Arg("rsa", required=False, kind="path", help="Public RSA key in your RSA folder (optional)"),
         ],
         flags=[YES],
         details="Paths are relative to the current folder (see cwd and cd).",
         examples=('encrypt report.pdf report.pdf.enx "my key"',
                   "encrypt --input a.zip --output a.enx --key s3cret --rsa work_public.pem"))
def encrypt_cmd(ctx, a):
    return run_crypto(ctx, "encrypt", a, a.get("rsa"))


@command("decrypt", aliases=["dec"], category="encryption", summary="Decrypt a file made by Enigmatrix",
         args=[
             Arg("input", kind="path", help="Encrypted file"),
             Arg("output", kind="path", help="Where to save the decrypted file"),
             Arg("key", required=False, secret=True, help="The key it was encrypted with"),
             Arg("rsa", required=False, kind="path", help="Private RSA key, if it was encrypted with RSA"),
         ],
         flags=[YES],
         details="Give the key, or the private RSA key for files encrypted with RSA.\n"
                 "Without --rsa, the key selected in the side panel is used.",
         examples=('decrypt report.pdf.enx report.pdf "my key"',
                   "decrypt --input a.enx --output a.zip --rsa work_private.pem"))
def decrypt_cmd(ctx, a):
    rsa = a.get("rsa")
    if not rsa and ctx.app.crypto.needs_rsa(ctx.session.resolve(a.input)):
        rsa = ctx.app.rsa_file
    return run_crypto(ctx, "decrypt", a, rsa)
