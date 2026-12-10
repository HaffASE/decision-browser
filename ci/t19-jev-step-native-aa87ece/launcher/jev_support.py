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


CHROME_VERSION = "160.0.8195.19"
PLATFORMS = {
    "linux": {"system":"Linux","machine":"x86_64","runner_os":"Linux","runner_arch":"X64",
              "job":"t19-jev-step-linux-amd64","binary_sha256":"eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9"},
    "macos": {"system":"Darwin","machine":"arm64","runner_os":"macOS","runner_arch":"ARM64",
              "job":"t19-jev-step-macos-arm64","binary_sha256":"8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"},
}
REF = "refs/heads/codex/t19-jev-step-native-aa87ece-keyless-v2-20261210"
CASES = ("stock_below","metered_below","metered_boundary")


def chrome_arguments(binary,profile):
    return [str(binary),"--headless=new","--remote-debugging-port=0","--remote-debugging-address=127.0.0.1",
            "--user-data-dir="+str(profile),"--no-first-run","--no-default-browser-check","--disable-background-networking",
            "--disable-component-update","--disable-sync","--metrics-recording-only","--window-size=900,700","about:blank"]
