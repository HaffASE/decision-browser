import re
from urllib.parse import urlsplit

CHECKPOINT_TEXT = ("This owned local diagnostic contains twenty numbered checkpoints. "
                   "Every checkpoint presents its number, an ordinary link to the next page, "
                   "and this description of the sequence. The final checkpoint displays the "
                   "arrival message. All pages belong to the same temporary loopback listener.")

def answer(criteria, selected):
    if selected not in criteria:
        raise ValueError("The response must select an actual offered choice")
    return {"type": "choice", "choice": selected, "confidence": 1.0,
            "probabilities": {key: float(key == selected) for key in criteria}}

def offered_response(engine, payload):
    """Select only the ordinary offered Continue anchor, or the observed final DONE."""
    page = payload["state"]["page"]
    if engine == "db":
        page = page["page"]
    path = urlsplit(page["url"]).path
    match = re.fullmatch(r"/page/([0-9]+)", path)
    checkpoint = 0 if path == "/start" else int(match[1]) if match else -1
    if not 0 <= checkpoint <= 20:
        raise ValueError("Expected an observed owned numbered checkpoint")
    complete = checkpoint == 20 and "Arrived at checkpoint 20" in page.get("text", "")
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

def page(self, number):
    if number == 20:
        return b'<!doctype html><title>Owned wire cap</title><h1>Arrived at checkpoint 20</h1>'
    # Same ordinary route across engines; each actual navigation changes URL/text.
    text = f'Checkpoint {number}. {CHECKPOINT_TEXT}'
    if self.mode == "bytes":
        text += "Ordinary owned fixture reference text. " * 1700
    forward = f'<a href="/page/{number + 1}">Continue to checkpoint {number + 1}</a>'
    previous = (f'<a href="/page/{number - 1}">Previous checkpoint {number - 1}</a>'
                if number else '<a href="/page/0">Checkpoint 0 overview</a>')
    links = (forward, previous) if number % 2 == 0 else (previous, forward)
    return (f'<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned wire cap</title>'
            f'<h1>Checkpoint {number}</h1><nav aria-label="Checkpoint navigation">' +
            ' '.join(links) + f'</nav><p>{text}</p></html>').encode()
