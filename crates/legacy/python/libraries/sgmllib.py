"""The parser of Python 2 for all that looks like HTML, which old copies of
BeautifulSoup build on."""

import re
from html.parser import HTMLParser

charref = re.compile("&#(?:([0-9]+)|[xX]([0-9a-fA-F]+))[^0-9a-fA-F]")
entityref = re.compile("&([a-zA-Z][-.a-zA-Z0-9]*)[^a-zA-Z0-9]")
incomplete = re.compile("&([a-zA-Z][a-zA-Z0-9]*|#[0-9]*)?")
interesting = re.compile("[&<]")
tagfind = re.compile("[a-zA-Z][-_.a-zA-Z0-9]*")


class SGMLParseError(RuntimeError):
    pass


class SGMLParser(HTMLParser):
    entitydefs = {"lt": "<", "gt": ">", "amp": "&", "quot": '"', "apos": "'"}

    def __init__(self, verbose=0):
        self.verbose = verbose
        HTMLParser.__init__(self, convert_charrefs=False)

    def reset(self):
        self.stack = []
        self.literal = self.nomoretags = 0
        HTMLParser.reset(self)

    def method(self, name):
        found = getattr(type(self), name, None)
        return found and getattr(self, name)

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)

    def handle_starttag(self, tag, attrs, *rest):
        # One without a value has its name as the value.
        attrs = [(k, k if v is None else v) for k, v in attrs]
        start, do = self.method("start_" + tag), self.method("do_" + tag)
        if start:
            self.stack.append(tag)
            start(attrs)
        elif do:
            do(attrs)
        else:
            self.unknown_starttag(tag, attrs)

    def handle_endtag(self, tag, *rest):
        end = self.method("end_" + tag)
        if not end:
            self.unknown_endtag(tag)
            return
        if tag in self.stack:
            del self.stack[len(self.stack) - 1 - self.stack[::-1].index(tag) :]
            end()

    def handle_charref(self, name):
        try:
            self.handle_data(chr(int(name[1:], 16) if name[0] in "xX" else int(name)))
        except ValueError:
            self.unknown_charref(name)

    def handle_entityref(self, name):
        if name in self.entitydefs:
            self.handle_data(self.entitydefs[name])
        else:
            self.unknown_entityref(name)

    def setnomoretags(self):
        self.nomoretags = self.literal = 1

    def setliteral(self, *_):
        self.literal = 1

    def unknown_starttag(self, tag, attrs):
        pass

    def unknown_endtag(self, tag):
        pass

    def unknown_charref(self, ref):
        pass

    def unknown_entityref(self, ref):
        pass
