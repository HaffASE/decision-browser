"""Exact-source hosted macOS Jev transport pins."""
import re
SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
BRANCH = "codex/t19-wire-two-hop-818cff5-macos-jev-keyless-20261211"
WORKFLOW = ".github/workflows/t19-wire-two-hop-818cff5-macos-jev-keyless.yml"
DRIVER = "ci/t19-wire-two-hop-818cff5-macos-jev"
TITLE = "Decision Browser 818cff5 macOS Jev native two-hop provider wire limits"
JOB = "wire-two-hop-macos-arm64"
ARTIFACT_PREFIX = "t19-wire-two-hop-818cff5-macos-jev"
CHROME_ARCHIVE_SHA = "37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b"
CHROME_BINARY_SHA = "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"
WHEEL_SHA = "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
LOCK_SHA = "9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835"
LIMITS = {"max_steps": 24, "max_provider_calls": 12, "max_seconds": 75, "max_input_bytes": 131072}


def requirements(data):
    declarations={};current=None
    for line in data.decode().splitlines():
        if not line: continue
        head=re.fullmatch(r'([A-Za-z0-9_-]+)==([A-Za-z0-9_.+-]+) \\',line)
        if head:
            name,version=head.groups();name=name.replace('_','-').lower();assert name not in declarations
            declarations[name]={'version':version,'sha256':[]};current=name;continue
        digest=re.fullmatch(r'    --hash=sha256:([a-f0-9]{64})(?: \\)?',line)
        assert digest and current is not None
        declarations[current]['sha256'].append(digest.group(1))
    assert declarations and all(row['sha256'] for row in declarations.values())
    return declarations
