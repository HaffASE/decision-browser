"""Pins for one exact-candidate public-document readiness run."""
SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
BRANCH = "codex/t19-public-dom-818cff5-keyless-v2-20261211"
WORKFLOW = ".github/workflows/t19-public-dom-818cff5-keyless-v2.yml"
DRIVER = "ci/t19-public-dom-818cff5"
TITLE = "Decision Browser 818cff5 native public T19 documentation witnesses v2"
CORPUS_SHA = "3f248b8a690b5009596c776561bd2f8498c13b493464079f8d2f2f2e41af0b04"
CHROME_VERSION = "160.0.8195.19"
PINS = {
    "linux": {
        "job": "public-linux-amd64",
        "runner": "ubuntu-22.04",
        "system": "Linux",
        "machine": "x86_64",
        "runner_os": "Linux",
        "runner_arch": "X64",
        "archive_sha256": "ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88",
        "binary_sha256": "eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9",
    },
    "macos": {
        "job": "public-macos-arm64",
        "runner": "macos-15",
        "system": "Darwin",
        "machine": "arm64",
        "runner_os": "macOS",
        "runner_arch": "ARM64",
        "archive_sha256": "37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b",
        "binary_sha256": "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb",
    },
}
