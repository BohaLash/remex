"""A small language server for the tests. It keeps texts as it is told, in the
units of the encoding that it chose, and writes what it gets into a file.

usage: server.py LOG ENCODING
"""

import json
import os
import re
import sys
import threading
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
            "codeActionProvider": {"resolveProvider": True},
            "executeCommandProvider": {"commands": ["do"]},
            "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
            "diagnosticProvider": {"interFileDependencies": True, "workspaceDiagnostics": False},
            "codeLensProvider": {"resolveProvider": True}, "documentLinkProvider": {"resolveProvider": True},
            "colorProvider": True,
            "workspace": {"fileOperations": {
                "willRename": {"filters": [{"scheme": "file", "pattern": {"glob": "**/*.py", "matches": "file"}}]},
                "didRename": {"filters": [{"pattern": {"glob": "**/*.py"}}]}}},
            "documentFormattingProvider": True, "documentRangeFormattingProvider": True,
            "documentSymbolProvider": True, "workspaceSymbolProvider": True, "documentHighlightProvider": True,
            "selectionRangeProvider": True, "callHierarchyProvider": True, "inlayHintProvider": True,
            "semanticTokensProvider": {"full": True, "legend": {
                "tokenTypes": ["variable", "function", "parameter"], "tokenModifiers": ["static", "definition"]}},
        }}
    if method == "textDocument/completion":
        note(context=params["context"])
        return completion(params)
    if method == "completionItem/resolve":
        note(resolve=params, text=list(docs.values())[0])
        new = {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "import it\n"}
        more = {"documentation": {"kind": "markdown", "value": "It **calls** <b>"}} if "call" in params["label"] else {}
        return {**params, **more, "additionalTextEdits": [new] if params["label"] == "imported" else []}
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
    if method == "textDocument/codeAction":
        return actions(params)
    if method == "textDocument/diagnostic":
        return diagnostics(params)
    if method == "textDocument/codeLens":
        uri, text = params["textDocument"]["uri"], docs[params["textDocument"]["uri"]]
        out = []
        for m in re.finditer(r"def (\w+)", text):
            at = span(text, *m.span(1))
            places = [{"uri": uri, "range": at}]
            out += [{"range": at, "data": m[1]},
                    {"range": at, "command": {"title": "<1 use>", "command": "editor.action.showReferences",
                                              "arguments": [uri, at["start"], places]}},
                    {"range": at, "command": {"title": "Unknown", "command": "other.thing"}}]
        return out
    if method == "codeLens/resolve":
        args = {"program": "/bin/echo", "args": ["ran", params["data"]], "cwd": root, "environment": {"A": "b"}}
        return {**params, "command": {"title": "▶︎ Run", "command": "rust-analyzer.runSingle",
                                      "arguments": [{"kind": "shell", "label": "x", "args": args}]}}
    if method == "textDocument/documentLink":
        text = docs[params["textDocument"]["uri"]]
        return [{"range": span(text, *m.span(1)), "data": m[1]} for m in re.finditer(r"see (\S+)", text)]
    if method == "documentLink/resolve":
        to = params["data"]
        return {**params, "target": to if ":" in to else "file://" + root + "/" + to}
    if method == "textDocument/documentColor":
        text = docs[params["textDocument"]["uri"]]
        part = lambda m, i: int(m[1][i : i + 2], 16) / 255
        return [{"range": span(text, *m.span()), "color": {"red": part(m, 0), "green": part(m, 2), "blue": part(m, 4), "alpha": 1}}
                for m in re.finditer(r"#([0-9a-f]{6})", text)]
    if method == "textDocument/colorPresentation":
        r, g, b = (round(params["color"][k] * 255) for k in ("red", "green", "blue"))
        return [{"label": f"rgb({r}, {g}, {b})"}, {"label": "red", "textEdit": {"range": params["range"], "newText": "red!"}}]
    if method == "workspace/willRenameFiles":
        old, new = (params["files"][0][k].rsplit("/", 1)[1][:-3] for k in ("oldUri", "newUri"))
        note(rename=[old, new])
        if new == "slow":
            time.sleep(0.4)
        changes = {}
        for uri, text in files():
            edits = [{"range": span(text, *m.span()), "newText": new} for m in re.finditer(rf"\b{old}\b", text)]
            if edits:
                changes[uri] = edits
        return {"changes": changes}
    if method == "codeAction/resolve":
        return {**params, "edit": {"changes": {params["data"]["uri"]: [
            {"range": params["data"]["range"], "newText": "good"}]}}}
    if method == "workspace/executeCommand":
        note(command=params)
        start = {"line": 0, "character": 0}
        send({"id": "x", "method": "workspace/applyEdit", "params": {"edit": {"changes": {
            params["arguments"][0]: [{"range": {"start": start, "end": start}, "newText": "done "}]}}}})
        return None
    if method == "textDocument/signatureHelp":
        note(signature=params["context"])
        text = docs[params["textDocument"]["uri"]]
        call = re.search(r"\(([^()]*)$", text[:offset(text, params["position"])])
        if not call:
            return None
        return {"activeParameter": call[1].count(","), "signatures": [
            {"label": "𝒳<f>(a, ab: b, b)", "documentation": {"kind": "markdown", "value": "**What** it does"},
             "parameters": [{"label": [6, 7]}, {"label": "ab: b", "documentation": "<second>"}, {"label": "b"}]},
            {"label": "f()"}]}
    if method in ("textDocument/formatting", "textDocument/rangeFormatting"):
        text = docs[params["textDocument"]["uri"]]
        note(format=params["options"], range=params.get("range"))
        if "slow" in text:
            time.sleep(0.5)
        a, b = (offset(text, params["range"][k]) for k in ("start", "end")) if "range" in params else (0, len(text))
        return [{"range": span(text, a, b), "newText": re.sub(r" +(?=\n|$)", "", text[a:b])}]
    if method == "textDocument/documentSymbol":
        text, found = docs[params["textDocument"]["uri"]], []
        for m in re.finditer(r"(class|def) (\w+)", text):
            one = {"name": m[2], "kind": 5 if m[1] == "class" else 12, "range": span(text, *m.span()),
                   "selectionRange": span(text, *m.span(2)), "children": []}
            (found[-1]["children"] if text[m.start() - 1] == " " else found).append(one)
        return found
    if method == "workspace/symbol":
        note(query=params["query"])
        return [{"name": m[1], "kind": 12, "location": {"uri": uri, "range": span(text, *m.span(1))}}
                for uri, text in files() for m in re.finditer(r"def (\w*" + params["query"] + r"\w*)", text)]
    if method == "textDocument/documentHighlight":
        text, m = docs[params["textDocument"]["uri"]], word(params)
        return [{"range": span(text, *x.span())} for x in re.finditer(r"\b" + m[0] + r"\b", text)] if m else None
    if method == "textDocument/selectionRange":
        text, out = docs[params["textDocument"]["uri"]], []
        for p in params["positions"]:
            m, line = word({**params, "position": p}), text.split("\n")[p["line"]]
            whole = {"start": {**p, "character": 0}, "end": {**p, "character": size(line)}}
            out.append({"range": span(text, *m.span()), "parent": {"range": whole}})
        return out
    if method == "textDocument/prepareCallHierarchy":
        uri, m = params["textDocument"]["uri"], word(params)
        at = span(docs[uri], *m.span())
        return [{"name": m[0], "kind": 12, "uri": uri, "range": at, "selectionRange": at}]
    if method in ("callHierarchy/incomingCalls", "callHierarchy/outgoingCalls"):
        item = params["item"]
        text = docs[item["uri"]]
        if method.endswith("outgoingCalls"):
            return [{"to": {**item, "name": "itself"}, "fromRanges": []}]
        calls = [span(text, m.start(1), m.end(1)) for m in re.finditer(r"(?<!def )\b(" + item["name"] + r")\(", text)]
        return [{"from": {**item, "name": "caller"}, "fromRanges": calls}]
    if method == "textDocument/inlayHint":
        text = docs[params["textDocument"]["uri"]]
        note(hints=params["range"])
        return [{"position": place(text, m.end()), "label": [{"value": ": <"}, {"value": "int>"}]} for m in re.finditer(r"𝒳", text)]
    if method == "textDocument/semanticTokens/full":
        text, data, last = docs[params["textDocument"]["uri"]], [], {"line": 0, "character": 0}
        for m in re.finditer(r"\w+", text):
            at = place(text, m.start())
            down = at["line"] - last["line"]
            defined = text[: m.start()].endswith("def ")
            kind = 1 if text[m.end():].startswith("(") else 2 if m[0] == "𝒳" else 0
            data += [down, at["character"] - (0 if down else last["character"]), size(m[0]), kind, 2 if defined else 0]
            last = at
        note(colors=len(data))
        return {"data": data}
    return None


class Busy(Exception):
    pass


asked = 0


def diagnostics(params):
    """What is only told if someone asks: about this file and those that it needs."""
    global asked
    asked += 1
    note(asked=params["textDocument"]["uri"].rsplit("/", 1)[1], before=params.get("previousResultId"))
    if asked == 1:
        raise Busy
    of = lambda uri: [{"range": span(docs[uri], *m.span()), "severity": 1, "message": "pulled"}
                      for m in re.finditer(r"\bpulled\b", docs[uri])]
    uri = params["textDocument"]["uri"]
    others = {u: {"kind": "full", "items": of(u)} for u in docs if u != uri}
    return {"kind": "full", "resultId": str(asked), "items": of(uri), "relatedDocuments": others}


def actions(params):
    uri, context = params["textDocument"]["uri"], params["context"]
    note(actions=params)
    text, top = docs[uri], {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}
    if context.get("only") == ["source.organizeImports"]:
        edit = {"changes": {uri: [{"range": top, "newText": "import it\n"}]}}
        return [] if text.startswith("import") else [{"title": "Sort", "kind": "source.organizeImports.fake", "edit": edit}]
    here = uri.rsplit("/", 1)[0] + "/"
    found = [
        {"title": "Do it", "command": "do", "arguments": [uri]},
        {"title": "Not now", "kind": "refactor", "disabled": {"reason": "no"}},
        {"title": "Elsewhere", "kind": "refactor", "command": {"title": "x", "command": "other.show"}},
        {"title": "Split", "kind": "refactor.move", "edit": {"documentChanges": [
            {"kind": "create", "uri": here + "new/n.py"},
            {"textDocument": {"uri": here + "new/n.py", "version": None}, "edits": [{"range": top, "newText": "new"}]},
            {"kind": "rename", "oldUri": here + "b.py", "newUri": here + "sub/c.py"},
            {"textDocument": {"uri": here + "sub/c.py", "version": None}, "edits": [{"range": top, "newText": "moved "}]},
            {"kind": "delete", "uri": here + "d.py"},
        ]}},
        {"title": "Out", "kind": "refactor.move", "edit": {"documentChanges": [
            {"kind": "rename", "oldUri": here + "a.py", "newUri": here.rsplit("/", 2)[0] + "/a.py"}]}},
    ]
    for d in context["diagnostics"]:
        found.append({"title": "Make it good", "kind": "quickfix", "isPreferred": True, "diagnostics": [d],
                      "data": {"uri": uri, "range": d["range"]}})
    return found


def told(method, params):
    if method == "initialized":
        send({"id": "w", "method": "client/registerCapability", "params": {"registrations": [
            {"id": "1", "method": "workspace/didChangeWatchedFiles", "registerOptions": {"watchers": [
                {"globPattern": "**/*.{py,t[a-x]t}"},
                {"globPattern": {"baseUri": "file://" + root + "/sub", "pattern": "?.x"}, "kind": 4}]}}]}})
    if method == "workspace/didRenameFiles":
        note(renamed=[params["files"][0][k].rsplit("/", 1)[1] for k in ("oldUri", "newUri")])
    if method == "workspace/didChangeWatchedFiles":
        note(files=[[c["uri"][len("file://" + root) + 1 :], c["type"]] for c in params["changes"]])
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
        if "refresh" in docs[uri]:
            again = {"id": "r", "method": "workspace/diagnostic/refresh"}
            threading.Timer(0.7, send, [again]).start()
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
        try:
            send({"id": message["id"], "result": answer(method, params)})
        except Busy:
            send({"id": message["id"], "error": {"code": -32802, "message": "busy", "data": {"retriggerRequest": True}}})
    elif method == "exit":
        note(end="exit")
        break
    else:
        told(method, params)
