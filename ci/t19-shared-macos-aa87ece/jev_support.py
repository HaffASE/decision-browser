"""Frozen shared Jev package pins and strict requirement parser."""
import re

CHROME_SHA = "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"
WHEEL_SHA = "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
REQUIREMENTS_SHA = "9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835"


def requirements(data):
    declarations = {}
    current = None
    for line in data.decode().splitlines():
        if not line:
            continue
        head = re.fullmatch(r"([A-Za-z0-9_-]+)==([A-Za-z0-9_.+-]+) \\", line)
        if head:
            name, version = head.groups()
            name = name.replace("_", "-").lower()
            assert name not in declarations
            declarations[name] = {"version": version, "sha256": []}
            current = name
            continue
        digest = re.fullmatch(r"    --hash=sha256:([a-f0-9]{64})(?: \\)?", line)
        assert digest and current is not None, "unpinned_requirement"
        declarations[current]["sha256"].append(digest.group(1))
    assert declarations and all(row["sha256"] for row in declarations.values())
    return declarations
