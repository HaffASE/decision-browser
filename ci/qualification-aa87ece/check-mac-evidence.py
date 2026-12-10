import sys, tarfile, pathlib, re
p = pathlib.Path(sys.argv[1])
if p.is_file():
    with tarfile.open(p,'r:gz') as archive:
        pattern=re.compile(rb'/Users/(?!runner(?:/|admin/))[A-Za-z0-9._-]+/')
        for member in archive:
            if member.isfile():
                if member.size > 256*1024*1024 or pattern.search(archive.extractfile(member).read()):
                    raise SystemExit('Local user path or oversized evidence member detected')
