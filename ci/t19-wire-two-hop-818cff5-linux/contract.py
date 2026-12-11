"""Exact-source Ubuntu two-hop transport pins."""
import re
SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
BRANCH = "codex/t19-wire-two-hop-818cff5-linux-keyless-v3-20261211"
WORKFLOW = ".github/workflows/t19-wire-two-hop-818cff5-linux-keyless-v3.yml"
DRIVER = "ci/t19-wire-two-hop-818cff5-linux"
TITLE = "Decision Browser 818cff5 Ubuntu native two-hop provider wire limits v3"
JOB = "wire-two-hop-linux-amd64"
ARTIFACT_PREFIX = "t19-wire-two-hop-818cff5-linux-v3"
PACKAGE = "decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"
ARCHIVE_SHA = "051a18ade918fbbce182467207193784c3c5b12e55c60d54e0013c897c8d5dad"
BINARY_SHA = "ef6917768b2aaff88e746eff65f788b727c7fabe89dad4cb6184f322107b0795"
CHROME_ARCHIVE_SHA = "ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88"
CHROME_BINARY_SHA = "eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9"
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
