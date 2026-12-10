"""Offered-choice parser from wire-v3, parameterized only by the owned target checkpoint."""
import re
from urllib.parse import urlsplit

def answer(criteria, selected):
    if selected not in criteria:
        raise ValueError("The response must select an actual offered choice")
    return {"type": "choice", "choice": selected, "confidence": 1.0,
            "probabilities": {key: float(key == selected) for key in criteria}}

def offered_response(engine, payload, target=25):
    """Select only the ordinary offered Continue anchor, or the observed final DONE."""
    page = payload["state"]["page"]
    if engine == "db":
        page = page["page"]
    path = urlsplit(page["url"]).path
    match = re.fullmatch(r"/page/([0-9]+)", path)
    checkpoint = 0 if path == "/start" else int(match[1]) if match else -1
    if not 0 <= checkpoint <= target:
        raise ValueError("Expected an observed owned numbered checkpoint")
    complete = checkpoint == target and f"Arrived at checkpoint {target}" in page.get("text", "")
    forward_label = f"Continue to checkpoint {checkpoint + 1}"
    forward_path = f"/page/{checkpoint + 1}"
    result = {}
    for name, question in payload["questions"].items():
        if question["type"] == "noul" and engine == "jev":
            result[name] = {"noul": float(complete or name == "prev_ok")}
            continue
        if question["type"] != "choice":
            raise ValueError("Unsupported offered question")
        criteria = question["criteria"]
        if engine == "db":
            matches = [key for key, label in criteria.items()
                       if (complete and label == "DONE — the requested goal is complete")
                       or (not complete and label == f'Click "{forward_label}"; path "{forward_path}"')]
        elif name == "operation":
            matches = ["DONE" if complete else "CLICK"]
        elif name == "click_target" and not complete:
            matches = [key for key, label in criteria.items()
                       if re.fullmatch(r"\[[^\]\r\n]+\] link " + re.escape(forward_label), str(label))]
        else:
            raise ValueError("Unexpected target-dependent question")
        if len(matches) != 1:
            raise ValueError("Expected one exact offered Continue or DONE")
        result[name] = answer(criteria, matches[0])
    return {"model": payload["model"], "answers": result,
            "usage": {"input_tokens": 1, "output_tokens": 1}}
