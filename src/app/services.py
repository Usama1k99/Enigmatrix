"""Validation and job building shared by the GUI rail and the terminal.

Nothing here re-implements the algorithm: plans are turned into calls to
``encryptor.encrypt_file`` / ``encryptor.decrypt_file`` / ``key_utils``
with exactly the arguments the old UI passed.
"""
from __future__ import annotations

import os
import time
from dataclasses import dataclass, field
from typing import Callable, Optional

import encryptor
import key_utils
import utils
from cfg import MIN_KEY_LEN

from .settings import Settings

ENC_EXT = ".enx"


class ServiceError(Exception):
    """A problem the user can fix. ``field`` says which input it belongs to."""
    def __init__(self, message: str, field: str = "general"):
        super().__init__(message)
        self.field = field


class NeedsBenchmark(ServiceError):
    def __init__(self, cores: int):
        super().__init__(f"Run a benchmark for {cores} cores first. It takes about 20 seconds.", "general")
        self.cores = cores


@dataclass
class Plan:
    op: str                         # "encrypt" | "decrypt"
    input: str
    output: str
    key: Optional[bytes]
    rsa_path: Optional[str]
    cores: int
    size: int
    est_size: Optional[int]
    est_time: float
    needs_rsa: bool = False
    extra: dict = field(default_factory=dict)

    @property
    def verb(self) -> str:
        return "Encrypt" if self.op == "encrypt" else "Decrypt"

    @property
    def past(self) -> str:
        return "Encrypted" if self.op == "encrypt" else "Decrypted"

    def summary_rows(self) -> list[tuple[str, str]]:
        rows = [("Input", self.input), ("Size", utils.readable_size(self.size))]
        if self.est_size is not None:
            rows.append(("Size after", f"about {utils.readable_size(self.est_size)}"))
        rows.append(("Output", self.output))
        if self.rsa_path:
            rows.append(("RSA key", os.path.basename(self.rsa_path)))
        rows.append(("Cores", str(self.cores)))
        t = format_seconds(self.est_time)
        rows.append(("Time", t if t.startswith("under") else f"about {t}"))
        return rows


def format_seconds(seconds: float) -> str:
    if seconds < 1:
        return "under a second"
    if seconds < 60:
        return f"{seconds:.0f} s" if seconds >= 10 else f"{seconds:.1f} s"
    m, s = divmod(int(round(seconds)), 60)
    return f"{m} min {s} s"


@dataclass
class RsaKey:
    filename: str
    kind: Optional[str]             # "public" | "private" | None

    @property
    def tag(self) -> str:
        return {"public": "pub", "private": "prv"}.get(self.kind or "", "?")

    @property
    def pair_name(self) -> str:
        for suffix in ("_public.pem", "_private.pem", ".pem"):
            if self.filename.endswith(suffix):
                return self.filename[: -len(suffix)]
        return self.filename


class RsaService:
    def __init__(self, settings: Settings):
        self.settings = settings

    @property
    def directory(self) -> str:
        return self.settings.rsa_directory

    def directory_ok(self) -> bool:
        d = self.directory
        return bool(d) and os.path.isdir(d)

    def keys(self) -> list[RsaKey]:
        if not self.directory_ok():
            return []
        return [RsaKey(f, key_utils.detect_rsa_key(os.path.join(self.directory, f)))
                for f in utils.get_rsa_files()]

    def find(self, name: str) -> Optional[RsaKey]:
        """Match a key by file name, with or without .pem."""
        keys = self.keys()
        for k in keys:
            if k.filename == name or k.filename == f"{name}.pem":
                return k
        lowered = name.lower()
        for k in keys:
            if k.filename.lower() in (lowered, f"{lowered}.pem"):
                return k
        return None

    def path(self, filename: str) -> str:
        return os.path.abspath(os.path.join(self.directory, filename))

    def pair_exists(self, name: str) -> bool:
        return os.path.exists(os.path.join(self.directory, f"{name}_private.pem"))

    def set_directory(self, path: str) -> str:
        path = os.path.abspath(path)
        if not os.path.isdir(path):
            raise ServiceError(f"No such folder: \"{path}\"", "rsa")
        self.settings.set_rsa_directory(path)
        return path

    def generate_job(self, name: str) -> Callable:
        name = name.strip()
        if not name:
            raise ServiceError("Give the new key pair a name", "rsa")
        if any(c in name for c in '\\/:*?"<>|'):
            raise ServiceError("Key names can't contain \\ / : * ? \" < > |", "rsa")
        if not self.directory:
            raise ServiceError("Choose a folder for RSA keys first", "rsa")
        directory = self.directory
        os.makedirs(directory, exist_ok=True)

        def run(signals):
            key_utils.generate_rsa_keypair(name, directory)
        return run


class CryptoService:
    def __init__(self, settings: Settings, rsa: RsaService):
        self.settings = settings
        self.rsa = rsa

    # -- helpers ------------------------------------------------------------
    def _timing(self, size: int) -> tuple[int, float]:
        cores = self.settings.cores
        bm = self.settings.benchmark_for(cores)
        if not bm:
            raise NeedsBenchmark(cores)
        return cores, utils.estimate_encryption_time(size, bm)

    @staticmethod
    def _check_paths(inp: str, out: str) -> None:
        if not inp:
            raise ServiceError("Choose a file first", "file")
        if not os.path.isfile(inp):
            raise ServiceError(f"No such file: \"{inp}\"", "file")
        if not out:
            raise ServiceError("Choose where to save the result", "output")
        out_dir = os.path.dirname(out)
        if not os.path.isdir(out_dir):
            raise ServiceError(f"No such folder: \"{out_dir}\"", "output")
        if os.path.normcase(os.path.abspath(inp)) == os.path.normcase(os.path.abspath(out)):
            raise ServiceError("Input and output can't be the same file", "output")

    def _rsa_path(self, rsa: str, want: str) -> str:
        if not self.rsa.directory_ok() and not os.path.isabs(rsa):
            raise ServiceError("Your RSA folder doesn't exist anymore. Choose it again.", "rsa")
        found = self.rsa.find(rsa) if not os.path.isabs(rsa) else None
        path = self.rsa.path(found.filename) if found else self.rsa.path(rsa)
        if not os.path.isfile(path):
            raise ServiceError(f"No such RSA key: \"{rsa}\"", "rsa")
        kind = key_utils.detect_rsa_key(path)
        if kind != want:
            verb = "Encrypting" if want == "public" else "Decrypting"
            raise ServiceError(f"{verb} needs a {want} key. \"{os.path.basename(path)}\" is {kind or 'not a key'}.", "rsa")
        return path

    @staticmethod
    def _check_key(key: Optional[str]) -> None:
        if not key:
            raise ServiceError(f"Enter a key (at least {MIN_KEY_LEN} characters)", "key")
        if key == "<key>":
            raise ServiceError("Replace <key> with your key", "key")
        if len(key) < MIN_KEY_LEN:
            raise ServiceError(f"Use at least {MIN_KEY_LEN} characters", "key")

    # -- output suggestions ---------------------------------------------------
    @staticmethod
    def _free(path: str) -> str:
        if not os.path.exists(path):
            return path
        base, ext = os.path.splitext(path)
        n = 1
        while os.path.exists(f"{base} ({n}){ext}"):
            n += 1
        return f"{base} ({n}){ext}"

    def suggest_output(self, inp: str, op: str) -> str:
        if op == "encrypt":
            return self._free(inp + ENC_EXT)
        if inp.lower().endswith(ENC_EXT):
            return self._free(inp[: -len(ENC_EXT)])
        base, ext = os.path.splitext(inp)
        return self._free(f"{base} (decrypted){ext}")

    # -- plans ---------------------------------------------------------------
    def plan_encrypt(self, inp: str, out: str, key: Optional[str], rsa: Optional[str] = None) -> Plan:
        self._check_paths(inp, out)
        self._check_key(key)
        rsa_path = self._rsa_path(rsa, "public") if rsa else None
        size, *_ = utils.file_info(inp)
        cores, est = self._timing(size)
        return Plan("encrypt", inp, out, key.encode(), rsa_path, cores, size,
                    utils.estimate_encrypted_size(size), est)

    def needs_rsa(self, inp: str) -> bool:
        if not inp or not os.path.isfile(inp) or not utils.check_encrypted(inp):
            return False
        return bool(utils.read_file_header(inp)[0])

    def plan_decrypt(self, inp: str, out: str, key: Optional[str], rsa: Optional[str] = None) -> Plan:
        self._check_paths(inp, out)
        if not utils.check_encrypted(inp):
            raise ServiceError("This file wasn't encrypted with Enigmatrix, or it's damaged. "
                               "Choose another file.", "file")
        rsa_flag, _, _ = utils.read_file_header(inp)
        size, *_ = utils.file_info(inp)
        if rsa_flag:
            if not rsa:
                raise ServiceError("This file was encrypted with an RSA key. Choose its private key.", "rsa")
            rsa_path, key_bytes = self._rsa_path(rsa, "private"), None
        else:
            self._check_key(key)
            rsa_path, key_bytes = None, key.encode()
        cores, est = self._timing(size)
        return Plan("decrypt", inp, out, key_bytes, rsa_path, cores, size, None, est,
                    needs_rsa=bool(rsa_flag))

    def job(self, plan: Plan) -> Callable:
        """The worker function for a plan; runs on a pool thread."""
        def run(signals):
            rsa_obj = key_utils.load_rsa_key(plan.rsa_path) if plan.rsa_path else None
            if plan.op == "encrypt":
                encryptor.encrypt_file(plan.input, plan.output, plan.key, rsa_obj, plan.cores, signals=signals)
            else:
                encryptor.decrypt_file(plan.input, plan.output, plan.key, rsa_obj, plan.cores, signals=signals)
        return run


class BenchmarkService:
    """The 100 MB benchmark, moved here unchanged from the old command handler."""
    TEST_FILE = "./assets/benchmark_testfile.bin"
    OUTPUT_FILE = "./assets/benchmark_output.enc"
    KEY = "testing@123"

    def __init__(self, settings: Settings):
        self.settings = settings

    @staticmethod
    def core_range() -> tuple[int, int]:
        return 1, os.cpu_count() or 2

    def job(self, cores: Optional[int]) -> tuple[int, Callable]:
        lo, hi = self.core_range()
        ncores = int(cores) if cores else utils.get_default_core_count()
        if not lo <= ncores <= hi:
            raise ServiceError(f"Core count must be between {lo} and {hi}, got {ncores}")
        settings = self.settings

        def run(signals):
            test_file = os.path.abspath(self.TEST_FILE)
            output_file = os.path.abspath(self.OUTPUT_FILE)
            try:
                if not os.path.exists(test_file):
                    signals.update_terminal.emit("Generating 100 MB test file…")
                    with open(test_file, "wb") as f:
                        f.write(os.urandom(100 * 1024 * 1024))
                signals.update_terminal.emit("Starting encryption…")
                start = time.time()
                encryptor.encrypt_file(test_file, output_file, self.KEY.encode(), cores=ncores, signals=signals)
                taken = time.time() - start
                settings.save_benchmark(ncores, taken)
                signals.update_terminal.emit(f"Benchmark completed in {taken:.4f} seconds.")
            finally:
                utils.del_file(test_file)
                utils.del_file(output_file)
        return ncores, run
