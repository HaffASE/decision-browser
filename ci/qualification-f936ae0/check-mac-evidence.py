import pathlib
import re
import sys
import tarfile

archive = pathlib.Path(sys.argv[1])
pattern = re.compile(rb"/(?:Users|home)/(?!runner(?:/|admin/))[A-Za-z0-9._-]+/")
if archive.is_file():
    with tarfile.open(archive, "r:gz") as tar:
        size = 0
        names = set()
        for member in tar:
            path = pathlib.PurePosixPath(member.name)
            metadata = [member.name, member.linkname, member.uname, member.gname, *member.pax_headers, *member.pax_headers.values()]
            if path.is_absolute() or '..' in path.parts or member.name in names or not (member.isfile() or member.isdir()):
                raise SystemExit("Unexpected evidence archive member")
            names.add(member.name)
            if any(pattern.search(value.encode('utf-8', 'surrogateescape')) for value in metadata):
                raise SystemExit("Local home path in evidence archive metadata")
            size += member.size
            if size > 256 * 1024 * 1024:
                raise SystemExit("Evidence archive size exceeded")
            if member.isfile() and pattern.search(tar.extractfile(member).read()):
                raise SystemExit("Local home path in evidence archive")
