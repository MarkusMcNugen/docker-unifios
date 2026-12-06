"""Debian version ordering and control-file paragraphs, as dpkg reads them.

compare(a, b) orders two versions the way `dpkg --compare-versions` does: by
epoch, then upstream version, then Debian revision, each part compared by
dpkg's verrevcmp, in which a tilde sorts before anything, even the end of the
string, letters sort before every other character, and digit runs compare as
numbers. paragraphs(text) yields each paragraph of a dpkg status or apt
Packages file as a dict of its fields.
"""


def _digit(char):
    return "0" <= char <= "9"


def _order(char):
    if not char or _digit(char):
        return 0
    if char.isascii() and char.isalpha():
        return ord(char)
    if char == "~":
        return -1
    return ord(char) + 256


def _verrevcmp(a, b):
    i = j = 0
    while i < len(a) or j < len(b):
        first_diff = 0
        while (i < len(a) and not _digit(a[i])) or (j < len(b) and not _digit(b[j])):
            ac = _order(a[i] if i < len(a) else "")
            bc = _order(b[j] if j < len(b) else "")
            if ac != bc:
                return ac - bc
            i += 1
            j += 1
        while i < len(a) and a[i] == "0":
            i += 1
        while j < len(b) and b[j] == "0":
            j += 1
        while i < len(a) and _digit(a[i]) and j < len(b) and _digit(b[j]):
            if not first_diff:
                first_diff = ord(a[i]) - ord(b[j])
            i += 1
            j += 1
        if i < len(a) and _digit(a[i]):
            return 1
        if j < len(b) and _digit(b[j]):
            return -1
        if first_diff:
            return first_diff
    return 0


def split(version):
    """A version's epoch, upstream version and Debian revision."""
    epoch, sep, rest = version.partition(":")
    if not sep:
        epoch, rest = "0", version
    if not epoch.isdigit():
        raise ValueError(f"version {version!r} has an epoch that is not a number")
    upstream, sep, revision = rest.rpartition("-")
    if not sep:
        upstream, revision = rest, ""
    if not upstream:
        raise ValueError(f"version {version!r} has no upstream version")
    return int(epoch), upstream, revision


def compare(a, b):
    """Negative when a sorts before b, zero when they are equal, positive
    when a sorts after b."""
    epoch_a, upstream_a, revision_a = split(a)
    epoch_b, upstream_b, revision_b = split(b)
    if epoch_a != epoch_b:
        return epoch_a - epoch_b
    return _verrevcmp(upstream_a, upstream_b) or _verrevcmp(revision_a, revision_b)


def paragraphs(text):
    """Each paragraph of a control file as a dict of its fields. A
    continuation line is joined to its field after a newline."""
    current = {}
    field = None
    for line in text.splitlines():
        if not line.strip():
            if current:
                yield current
            current, field = {}, None
        elif line[0] in " \t":
            if field is None:
                raise ValueError(f"a continuation line comes before any field: {line!r}")
            current[field] += "\n" + line[1:]
        else:
            name, sep, value = line.partition(":")
            if not sep:
                raise ValueError(f"a line names no field: {line!r}")
            field = name
            current[field] = value.strip()
    if current:
        yield current
