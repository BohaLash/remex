"""A small language server for the tests. It keeps texts as it is told, in the
units of the encoding that it chose, and writes what it gets into a file.

usage: server.py LOG ENCODING
"""

import json
import os
import re
import sys
import time

log, encoding = open(sys.argv[1], "a", encoding="utf-8"), sys.argv[2]
codec = {"utf-8": "utf-8", "utf-16": "utf-16-le", "utf-32": "utf-32-le"}[encoding]
unit = {"utf-8": 1, "utf-16": 2, "utf-32": 4}[encoding]
root, docs = "", {}


def note(**what):
    log.write(json.dumps(what, ensure_ascii=False, sort_keys=True) + "\n")
    log.flush()


def frame(message):
    text = json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False).encode()
    return b"Content-Length: %d\r\nContent-Type: x\r\n\r\n" % len(text) + text


def send(*messages):
    """All at once, but in parts that end anywhere, also within a letter."""
    data = b"".join(map(frame, messages))
    for cut in (7, 30, data.find(b"\xf0") + 2, len(data) - 3):
        if 0 < cut < len(data):
            os.write(1, data[:cut])
            data = data[cut:]
            time.sleep(0.002)
    while data:
        data = data[os.write(1, data):]


def size(text):
    return len(text.encode(codec)) // unit


def offset(text, place):
    lines = text.split("\n")
    line = lines[place["line"]].encode(codec)[: place["character"] * unit].decode(codec)
    return sum(len(l) + 1 for l in lines[: place["line"]]) + len(line)


def place(text, at):
    before = text[:at]
    return {"line": before.count("\n"), "character": size(before[before.rfind("\n") + 1 :])}


def span(text, a, b):
    return {"start": place(text, a), "end": place(text, b)}


def word(params):
    text = docs[params["textDocument"]["uri"]]
    at = offset(text, params["position"])
    return next((m for m in re.finditer(r"\w+", text) if m.start() <= at <= m.end()), None)


def files():
    """The texts of all files, as in the editor or on the disk."""
    for name in sorted(os.listdir(root)):
        if name.endswith(".py"):
            uri = "file://" + root + "/" + name
            yield uri, docs[uri] if uri in docs else open(root + "/" + name, encoding="utf-8", newline="").read()


def problems(uri, version):
    text = docs[uri]
    found = [
        {"range": span(text, *m.span()), "severity": 1 if m[0] == "bad" else 2, "source": "fake", "code": "E1",
         "message": "<a href='subl:exit'>" + m[0] + "</a>\nmore"}
        for m in re.finditer(r"\b(bad|odd)\b", text)
    ]
    return {"method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": version, "diagnostics": found}}


def completion(params):
    text = docs[params["textDocument"]["uri"]]
    at = offset(text, params["position"])
    start = at - len(re.search(r"[\w𝒳]*$", text[:at])[0])
    edit = lambda new, a=start: {"range": span(text, a, at), "newText": new}
    items = [
        {"label": "zeta", "sortText": "1", "kind": 3, "detail": "int", "documentation": "What <b>it</b> is\nand"},
        {"label": " call(a, b)", "filterText": "call", "insertTextFormat": 2, "sortText": "2",
         "textEdit": edit("call(${1:a}, ${2|x,y|})$0")},
        {"label": "imported", "sortText": "3", "textEdit": edit("imported"), "data": {"empty": [], "n": 1}},
        {"label": "cost", "sortText": "4", "textEdit": edit("co$t\\")},
    ]
    if text[:start].endswith("self."):
        items = [{"label": "x𝒳", "filterText": "x", "textEdit": edit("(x𝒳)", start - 5)}]
    return {"isIncomplete": False, "items": items}


def answer(method, params):
    global root
    if method == "initialize":
        root = params["rootUri"][7:]
        note(init=params["initializationOptions"], process=params["processId"], pid=os.getpid(), cwd=os.getcwd())
        return {"capabilities": {
            "positionEncoding": encoding,
            "textDocumentSync": {"openClose": True, "change": 2, "save": {"includeText": True}},
            "completionProvider": {"triggerCharacters": ["."], "resolveProvider": True},
            "hoverProvider": True, "definitionProvider": True, "referencesProvider": {},
            "renameProvider": {"prepareProvider": True},
        }}
    if method == "textDocument/completion":
        note(context=params["context"])
        return completion(params)
    if method == "completionItem/resolve":
        note(resolve=params, text=list(docs.values())[0])
        new = {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "import it\n"}
        return {**params, "additionalTextEdits": [new] if params["label"] == "imported" else []}
    if method == "textDocument/hover":
        m = word(params)
        text = "**" + m[0] + "** <script> [x](subl:exit) [y](https://x.y)\n```c\na < b\n```"
        if m[0] == "two":
            text = "[x](https://x.y/c_(d) \"t\")\n" + "-" * 9000 + "x\n" + " " * 9000 + "[a](" + "a" * 900
        return {"contents": {"kind": "markdown", "value": text}}
    if method in ("textDocument/definition", "textDocument/references"):
        name, found = word(params)[0], []
        for uri, text in files():
            text = text.replace("\r\n", "\n")
            before = "def " if method.endswith("definition") else ""
            for m in re.finditer(before + r"(" + name + r")\b", text):
                found.append({"uri": uri, "range": span(text, *m.span(1))})
        return found
    if method == "textDocument/prepareRename":
        m, text = word(params), docs[params["textDocument"]["uri"]]
        return {"range": span(text, *m.span()), "placeholder": m[0]} if m[0] != "fixed" else None
    if method == "textDocument/rename":
        name, new, changes = word(params)[0], params["newName"], {}
        for uri, text in files():
            text = text.replace("\r\n", "\n")
            edits = [{"range": span(text, *m.span()), "newText": new} for m in re.finditer(rf"\b{name}\b", text)]
            if edits:
                changes[uri] = edits
        if new == "outside":
            changes["file:///etc/hosts"] = [{"range": span("", 0, 0), "newText": "x"}]
        if new == "slow":
            time.sleep(0.3)
        if new == "folder":
            return {"documentChanges": [{"kind": "delete", "uri": "file://" + root}]}
        return {"changes": changes}
    return None


def told(method, params):
    if method == "textDocument/didOpen":
        d = params["textDocument"]
        docs[d["uri"]] = d["text"]
        note(open=d["uri"], language=d["languageId"], text=d["text"])
        send({"method": "$/progress", "params": {"token": 1, "value": {"kind": "begin", "title": "Look"}}},
             problems(d["uri"], d["version"]),
             {"id": "q", "method": "workspace/configuration", "params": {"items": [{"section": "a.b"}, {"section": "c"}]}},
             {"id": "e", "method": "workspace/applyEdit", "params": {"edit": {}}})
    if method == "textDocument/didChange":
        uri = params["textDocument"]["uri"]
        for c in params["contentChanges"]:
            text = docs[uri]
            if "range" in c:
                a, b = offset(text, c["range"]["start"]), offset(text, c["range"]["end"])
                docs[uri] = text[:a] + c["text"] + text[b:]
            else:
                docs[uri] = c["text"]
        note(text=docs[uri], parts=len(params["contentChanges"]))
        if "crash" in docs[uri]:
            sys.stderr.write("it hurts\n")
            sys.exit(3)
        if "nonsense" in docs[uri]:
            os.write(1, b"Content-Length: 3\r\n\r\n{]}")
        send(problems(uri, params["textDocument"]["version"]))
    if method == "textDocument/didSave":
        note(saved=params["text"])
    if method == "textDocument/didClose":
        note(closed=docs.pop(params["textDocument"]["uri"]))


while True:
    length = 0
    while (line := sys.stdin.buffer.readline().strip()):
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    if not length:
        note(end="no more input")
        break
    message = json.loads(sys.stdin.buffer.read(length))
    method, params = message.get("method"), message.get("params")
    if method is None:
        note(answer=message["id"], result=message.get("result"), error=message.get("error"))
    elif "id" in message:
        send({"id": message["id"], "result": answer(method, params)})
    elif method == "exit":
        note(end="exit")
        break
    else:
        told(method, params)
