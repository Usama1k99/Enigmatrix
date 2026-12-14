# PyInstaller build for Enigmatrix (one-folder, windowed).
#   cd src
#   ..\encvenv\Scripts\python.exe -m PyInstaller Enigmatrix.spec --noconfirm
# Output: src/dist/Enigmatrix/ with Enigmatrix.exe, _internal/, assets/ and terminal_texts/.
# The app reads assets/, terminal_texts/ and config.json next to the exe, so those are
# copied beside it rather than bundled inside _internal.
import os
import shutil

# Python modules the app never imports. Keeping them out shrinks the bundle and
# avoids dragging in their DLLs (tk/tcl, sqlite, ssl, etc.).
EXCLUDES = [
    # GUI toolkits / tooling we don't use
    "tkinter", "_tkinter", "turtle", "turtledemo", "idlelib", "pydoc", "pydoc_data",
    # tests and dev tooling
    "unittest", "doctest", "pdb", "test", "lib2to3", "distutils", "setuptools", "pip",
    "tests",
    # networking, web, mail, databases, async
    "ssl", "_ssl", "http", "urllib3", "xmlrpc", "email", "smtplib", "ftplib", "imaplib",
    "poplib", "socketserver", "asyncio", "sqlite3", "_sqlite3", "dbm",
    "xml", "xml.etree", "html", "webbrowser",
    # misc stdlib the app doesn't touch
    "curses", "multiprocessing", "lzma", "_lzma", "bz2", "_bz2", "csv", "decimal",
    "_decimal", "statistics", "fractions", "zoneinfo", "wsgiref", "venv", "ensurepip",
    # unused third-party
    "psutil", "win32com", "pywintypes", "matplotlib", "PIL", "scipy", "pandas",
    "numpy.f2py", "numpy.distutils", "numpy.testing", "numpy._pyinstaller",
    "Crypto.SelfTest",
    # PyQt6 modules other than QtCore/QtGui/QtWidgets
    "PyQt6.QtNetwork", "PyQt6.QtSvg", "PyQt6.QtSvgWidgets", "PyQt6.QtPdf",
    "PyQt6.QtPdfWidgets", "PyQt6.QtOpenGL", "PyQt6.QtOpenGLWidgets", "PyQt6.QtQml",
    "PyQt6.QtQuick", "PyQt6.QtQuickWidgets", "PyQt6.QtMultimedia", "PyQt6.QtWebEngineCore",
    "PyQt6.QtWebEngineWidgets", "PyQt6.QtSql", "PyQt6.QtTest", "PyQt6.QtPrintSupport",
    "PyQt6.QtDBus", "PyQt6.QtBluetooth", "PyQt6.QtPositioning", "PyQt6.QtSensors",
    "PyQt6.QtSerialPort", "PyQt6.QtXml", "PyQt6.QtDesigner", "PyQt6.QtHelp",
]

# Qt binaries/plugins that come along with QtGui/QtWidgets but the app never loads.
# Kept: platforms/qwindows (the window itself) and imageformats/qico (window icon).
DROP_BINARIES = (
    "opengl32sw.dll",            # software OpenGL fallback (~20 MB); nothing uses OpenGL
    "Qt6Network.dll", "Qt6Pdf.dll", "Qt6Svg.dll", "Qt6OpenGL.dll", "Qt6Qml.dll",
    "Qt6Quick.dll", "Qt6VirtualKeyboard.dll", "d3dcompiler_47.dll",
)
DROP_PLUGIN_DIRS = ("tls", "networkinformation", "iconengines", "generic", "styles",
                    "platforminputcontexts", "printsupport")
KEEP_IMAGEFORMATS = ("qico.dll",)


def _keep(entry) -> bool:
    dest = entry[0].replace("\\", "/")
    name = dest.rsplit("/", 1)[-1]
    if name in DROP_BINARIES:
        return False
    if "/Qt6/translations/" in dest or dest.endswith("/Qt6/translations"):
        return False
    if "/Qt6/plugins/" in dest:
        sub = dest.split("/Qt6/plugins/", 1)[1].split("/", 1)[0]
        if sub in DROP_PLUGIN_DIRS:
            return False
        if sub == "platforms" and name != "qwindows.dll":
            return False
        if sub == "imageformats" and name not in KEEP_IMAGEFORMATS:
            return False
    return True


a = Analysis(
    ["main.pyw"],
    pathex=["."],
    binaries=[],
    datas=[],
    hiddenimports=["terminal.commands"],
    hookspath=[],
    runtime_hooks=[],
    excludes=EXCLUDES,
    noarchive=False,
    optimize=1,
)
a.binaries = [b for b in a.binaries if _keep(b)]
a.datas = [d for d in a.datas if _keep(d)]

pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name="Enigmatrix",
    icon="assets/Enigmatrix.ico",
    console=False,
    upx=False,
    debug=False,
    strip=False,
    contents_directory="_internal",
)

coll = COLLECT(exe, a.binaries, a.datas, strip=False, upx=False, name="Enigmatrix")

# Resources the app opens by relative path, placed beside the exe.
out = os.path.join(DISTPATH, "Enigmatrix")
for folder in ("assets", "terminal_texts"):
    dst = os.path.join(out, folder)
    shutil.rmtree(dst, ignore_errors=True)
    shutil.copytree(folder, dst, ignore=shutil.ignore_patterns("benchmark_testfile.bin", "*.graphml"))
