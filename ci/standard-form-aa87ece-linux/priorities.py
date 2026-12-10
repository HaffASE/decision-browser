"""Preserved fixture choices, extracted from the verified original harness."""

SCOPES = {
    "hotel": ['Click "Find stays"'],
    "calendar": ['Click "Departure"', 'Click "September 20, 2026"', 'Click "Done"'],
    "consent": ['Click "Reject all"', 'Click "Find routes"'],
    "below_fold": ['Click "Mark evidence as read"'],
    "article": ['Click "Search articles"'],
    "autocomplete": ['Click "Zurich Airport (ZRH)"'],
    "delayed_menu": ['Click "Sections"'],
}

PRIORITIES = {
    "hotel": ['Fill "Destination"', 'Click "Find stays"', 'Select "Design" for "Stay category"',
              'Check "Free cancellation"', 'Click "Casa Flora"'],
    "calendar": SCOPES["calendar"],
    "consent": ['Click "Reject all"', 'Fill "From"', 'Click "Find routes"'],
    "below_fold": ['Click "Mark evidence as read"', "Scroll down"],
    "article": ['Fill "Search query"', 'Click "Search articles"', "Click \"Gödel's incompleteness theorems\""],
    "autocomplete": ['Fill "Origin"', 'Click "Zurich Airport (ZRH)"', "Wait"],
    "delayed_menu": ['Click "Sections"', 'Click "Society"', "Wait"],
}

ALLOWED_REPETITIONS = ("Wait", "Scroll down")

def match_choice(choices, priorities, chosen):
    for priority in priorities:
        if priority in chosen and priority not in ALLOWED_REPETITIONS:
            continue
        matching = [(key, text) for key, text in choices.items()
                    if text == priority or text.startswith(priority + " ")
                    or text.startswith(priority + ";") or text.startswith(priority + " —")]
        if len(matching) > 1:
            raise ValueError(f"ambiguous fixture choice for {priority}")
        if matching:
            chosen.add(priority)
            return matching[0]
    raise ValueError("no expected next fixture action")
