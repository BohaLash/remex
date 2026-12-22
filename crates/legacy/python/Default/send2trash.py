import sublime


def send2trash(path):
    sublime._call("app.trash", path)
