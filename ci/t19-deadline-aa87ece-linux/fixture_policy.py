"""Test-only exact pinned Jev stuck rule; never imported by a native runtime arm."""
from html.parser import HTMLParser

NO_PROGRESS_STREAK = 3
PREV_OK_THRESHOLD = 0.6

def stuck(self, space):
    """The escalation reason if the run is going nowhere, else None."""
    recent = self.steps[-NO_PROGRESS_STREAK:]
    if len(recent) < NO_PROGRESS_STREAK:
        return None
    stalled = [step for step in recent if step['kind'] != 'wait' and (not step['page_changed']) and (step['prev_ok'] is None or step['prev_ok'] < PREV_OK_THRESHOLD)]
    if len(stalled) == NO_PROGRESS_STREAK:
        return 'too_many_controls' if space.omitted else 'stuck_loop'
    recent_choices = {(step['operation'], step['target']) for step in recent}
    if len(recent_choices) == 1 and recent[-1]['operation'] not in {'SCROLL_DOWN', 'SCROLL_UP'}:
        return 'stuck_loop'
    return None

class Links(HTMLParser):
    def __init__(self):
        super().__init__();self.anchors=[];self.current=None;self.forbidden=[]
    def handle_starttag(self,tag,attrs):
        attrs=dict(attrs)
        if tag in ('script','style','button','input','select','textarea','iframe'):self.forbidden.append(tag)
        if any(name in attrs for name in ('style','hidden','inert')) or attrs.get('aria-hidden')=='true':self.forbidden.append('hidden-control')
        if tag=='a':self.current={'href':attrs['href'],'label':''};self.anchors.append(self.current)
    def handle_endtag(self,tag):
        if tag=='a':self.current=None
    def handle_data(self,value):
        if self.current is not None:self.current['label']+=value


def expected_link_refs(html):
    # The pinned snapshot.js collects reachable controls in querySelectorAll DOM order,
    # then assigns ref='e'+(index+1). Fixture has only two plain visible anchors.
    parsed=Links();parsed.feed(html.decode());assert not parsed.forbidden
    assert len(parsed.anchors)==2
    return [dict(anchor,ref='e'+str(index+1)) for index,anchor in enumerate(parsed.anchors)]

PINNED_AGENT_SHA256 = '3a88cb3f86a411a3e620391750a0ac36ff5ed2aaa0984ceefc01fa9abb4a65c4'
PINNED_SNAPSHOT_SHA256 = '6a80df43ef269fe01f76c73854bb724bf8e5598310aca403efb2127501fcb041'
PINNED_WHEEL_SHA256 = 'e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed'
