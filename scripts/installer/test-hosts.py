"""Pass the installed IME's in-memory commits to real Windows editors.
No system registration, host keyboard injection, clipboard or user documents.
Requires Python x64 with pywin32. Use a disposable working directory.
"""
import argparse
import ctypes as c
import json
import os
from pathlib import Path
import subprocess
import tempfile
import win32com.client
import win32gui
import win32con

CASES = [
    ("nihao", "你好"),
    ("yibanban", "一般般"),
    ("yi'banban", "一般般"),
    ("zhongguren", "中国人"),
    ("zuoshene", "做什么"),
    ("zhegwentiyouyigebug", "这个问题有一个bug"),
    ("caangku", "仓库"),
    ("jintan", "金坛"),
]


def commits(base):
    p, s, i = c.c_void_p, c.c_char_p, c.c_int
    with os.add_dll_directory(str(base)):
        dll = c.CDLL(str(base / "tj_ffi.dll"))

        def func(key, out, *inputs):
            f = getattr(dll, "tj_" + key)
            f.argtypes, f.restype = inputs, out
            return f

        create = func("engine_open", p, s, s)
        destroy = func("engine_destroy", None, p)
        session = func("session_create", p, p, s)
        close = func("session_destroy", None, p)
        char = func("session_handle_char_json", p, p, c.c_uint32, i)
        select = func("session_select_json", p, p, i)
        free = func("string_free", None, p)

        def read(ptr):
            if not ptr:
                raise ValueError("null response")
            try:
                return json.loads(c.string_at(ptr))
            finally:
                free(ptr)

        engine = create(*(str(base / "data" / name).encode() for name in
                          ["tongjia.tjdict", "wanxiang-lts-zh-hans.gram"]))
        if not engine:
            raise ValueError("asset load failed")
        answers = []
        try:
            for raw, gold in CASES:
                handle = session(engine, None)
                if not handle:
                    raise ValueError("session failed")
                try:
                    for ch in raw:
                        reply = read(char(handle, ord(ch), 0))
                    assert reply["snapshot"]["candidates"][0]["text"] == gold, raw
                    result = read(select(handle, 0))
                    assert result["commit_text"] == gold, result
                    answers.append(result["commit_text"])
                finally:
                    close(handle)
        finally:
            destroy(engine)
        return answers


def native_edit(words):
    lib = c.WinDLL("Msftedit.dll")
    for cls in ("EDIT", "RICHEDIT50W"):
        handle = win32gui.CreateWindowEx(0, cls, "", win32con.WS_POPUP | win32con.ES_MULTILINE,
                                         0, 0, 320, 64, 0, 0, 0, None)
        try:
            for word in words:
                win32gui.SetWindowText(handle, "前（）后")
                win32gui.SendMessage(handle, win32con.EM_SETSEL, 2, 2)
                win32gui.SendMessage(handle, win32con.EM_REPLACESEL, 1, word)
                assert win32gui.GetWindowText(handle) == f"前（{word}）后", cls
        finally:
            win32gui.DestroyWindow(handle)
        print(cls, "PASS", len(words))


def word_editor(words):
    # DispatchEx creates a dedicated Word instance. Never operate on ActiveDocument.
    word = win32com.client.DispatchEx("Word.Application")
    doc = None
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        doc = word.Documents.Add(Visible=False)
        for item in words:
            doc.Content.Text = "前（）后"
            doc.Range(2, 2).Text = item
            assert doc.Content.Text.rstrip("\r") == f"前（{item}）后"
        print("Word",word.Version,"PASS",len(words))
    finally:
        if doc is not None:
            doc.Close(0)
        if word.Documents.Count == 0:
            word.Quit(0)


def edge_editor(words, root):
    edge = next(Path(os.environ[key]) / "Microsoft/Edge/Application/msedge.exe"
                for key in ("ProgramFiles(x86)", "ProgramFiles") if
                (Path(os.environ[key]) / "Microsoft/Edge/Application/msedge.exe").exists())
    d = Path(tempfile.mkdtemp(prefix="edge-", dir=root))
    page = d / "test.html"
    page.write_text("""<!doctype html><meta charset=utf-8><input><textarea></textarea>
<div contenteditable=true></div><output></output><script>
let ok=0;
for (const node of document.querySelectorAll('input,textarea,div')) {
  for (const value of """ + json.dumps(words) + """) {
    node.focus();
    if(node.isContentEditable) {
      node.textContent='前（）后';
      getSelection().collapse(node.firstChild, 2);
    } else {
      node.value='前（）后';
      node.setSelectionRange(2,2);
    }
    document.execCommand('insertText', false, value);
    if ((node.isContentEditable?node.textContent:node.value) === '前（'+value+'）后') ok++;
  }
}
document.querySelector('output').textContent = ok;
</script>""", encoding="utf8")
    res = subprocess.run([str(edge), "--headless", "--no-first-run", "--no-default-browser-check",
                          "--disable-background-networking", "--disable-sync", "--disable-extensions",
                          "--user-data-dir="+str(d/"profile"), "--dump-dom", page.as_uri()],
                         capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=65)
    if f"<output>{3*len(words)}</output>".encode() not in res.stdout:
        raise RuntimeError(f"Edge result {res.returncode}, DOM bytes {len(res.stdout)}")
    print("Edge input, textarea, contenteditable PASS", 3*len(words))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base",type=Path)
    parser.add_argument("--scratch",type=Path, required=True)
    args = parser.parse_args()
    words = commits(args.base.resolve())
    print("Packaged candidate selection PASS", len(words))
    native_edit(words)
    edge_editor(words, args.scratch.resolve())
    word_editor(words)
