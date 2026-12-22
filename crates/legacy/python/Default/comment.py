def build_comment_data(view, pt):
    """What starts a comment to the end of the line, and what surrounds others;
    with whether the comment goes to the start of the line."""
    names = {x["name"]: x["value"] for x in view.meta_info("shellVariables", pt) or []}
    lines, blocks = [], []
    for n in ("", *("_%d" % i for i in range(1, 10))):
        start = names.get("TM_COMMENT_START" + n)
        if start is None:
            continue
        end = names.get("TM_COMMENT_END" + n)
        plain = names.get("TM_COMMENT_DISABLE_INDENT" + n) == "yes"
        if end is None:
            lines += [(start, plain)] + ([(start.strip(), plain)] if start.strip() != start else [])
        else:
            blocks += [(start, end, plain)]
            if (start.strip(), end.strip()) != (start, end):
                blocks.append((start.strip(), end.strip(), plain))
    return lines, blocks
