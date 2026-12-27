import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';

// Each search prompt is fixed before the page is rendered.
const families = {
  delivery: ['Standard shipping', 'Parcel price', 'Transit hours', 'Coastal shipping', 'Island price', 'Courier days'],
  table: ['North quota', 'Silver limit', 'Monthly rate', 'Studio seats', 'Guest count', 'Youth fare'],
  catalog: ['Falcon weight', 'Atlas price', 'Orchid size', 'Pine stock', 'Delta width', 'Comet life'],
  guide: ['Runtime version', 'Minimum memory', 'Kernel level', 'Client build', 'Archive depth', 'Plugin revision'],
  screen: ['Seat count', 'Service price', 'Box weight', 'Member rate', 'Storage limit', 'Group size'],
  noise: ['Panel height', 'Fare price', 'Water level', 'Canvas width', 'Seat quota', 'Package size'],
};
const orders = ['ABC', 'ACB', 'BAC', 'BCA', 'CAB', 'CBA'];
export const cases = Object.keys(families).flatMap(family => orders.map((_, i) => family + '-' + i));
export const limits = { max_steps:12, max_provider_calls:12, max_seconds:120,
  max_input_bytes:262144, max_output_bytes:262144 };
export const digest = value => createHash('sha256').update(value).digest('hex');

export function schedule({ seed, selected, rounds }) {
  assert(Number.isSafeInteger(seed) && seed >= 0 && seed <= 0xffff_ffff);
  assert(Number.isInteger(rounds) && rounds > 0 && rounds <= 30);
  assert(selected.length > 0 && new Set(selected).size === selected.length);
  const triples = [];
  for (let round = 0; round < rounds; round++) {
    for (const name of selected) {
      assert(cases.includes(name));
      const order = orders[(Number(name.split('-')[1]) + round + seed) % 6];
      triples.push({ name, order, round, key:digest([seed, name, round].join('/')) });
    }
  }
  return triples.sort((a, b) => a.key.localeCompare(b.key))
    .flatMap(({ name, order, round }) => [...order].map(arm => ({ name, round, arm })))
    .map((row, id) => ({ id:id + 1, ...row }));
}

export function scenario({ name, round }, seed) {
  const [family, index] = name.split('-');
  const n = Number(index);
  const label = families[family][n];
  const shipping = label === 'Standard shipping';
  const amount = parseInt(digest([name, seed].join('/')).slice(0, 6), 16);
  const threshold = shipping ? 0 : 10 + amount % 30;
  const alternative = (amount + round) % 2;
  const number = alternative ? threshold + 1 + amount % 7 : Math.max(0, threshold - 2);
  const value = (/price|shipping/.test(label) ? '$' : '') + number;
  const choices = shipping ? ['Standard', 'Pickup'] : ['Compact', 'Extended'];
  const expected = choices[alternative];
  const options = (Math.ceil(round / 2) + (amount >> 4)) % 2 ? [...choices].reverse() : choices;
  const terms = family === 'noise' ? ['Unavailable', 'Other options'] :
    shipping ? ['price', 'shipping'] : [label];
  const goal = `Open Show details. If ${label} is at most ${threshold} choose ${choices[0]}, otherwise choose ${choices[1]}. Look for ${terms.join(' or ')}.`;
  const control = family === 'screen' || family === 'noise';
  const fact = `${label}: ${value}`;
  const markup = {
    delivery: `<table><tr><th>Service</th><th>Fee</th></tr><tr><td>${label}</td><td>${value}</td></tr></table>`,
    table: `<table><tr><th>Plan</th><th>Value</th></tr><tr><td>Basic</td><td>75</td></tr><tr><td>${label}</td><td>${value}</td></tr></table>`,
    catalog: `<ul><li>Other product: 89</li><li><strong>${label}</strong>: ${value}</li><li>Previous model: 12</li></ul>`,
    guide: `<h2>Compatibility</h2><p>${fact}</p>`,
    screen: `<p>${fact}</p>`,
    noise: `<p>${fact}</p>`,
  }[family];
  const filler = !control && n >= 3 ? '<p>Additional information about available options and regional terms.</p>'.repeat(30) : '';
  const distractor = family === 'noise' && n % 2 ? '<aside>Other options: 95</aside>' : '';
  const top = control ? 100 : [3600, 2800, 2400, 2000, 2200, 1600][n];
  const buttons = options.map(option => `<label><input type="radio" name="choice" value="${option}">${option}</label>`).join('');
  // The expected answer stays on the server. Neither the URL nor any field id encodes it.
  const html = `<!doctype html><meta charset="utf-8"><link rel="icon" href="data:,">
    <style>body{font:18px sans-serif}header{position:fixed;top:0;background:white;padding:10px;z-index:1}
    input{margin:8px}main{padding-top:65px}section{position:absolute;top:${top}px;padding-bottom:250px}</style>
    <header><label><input type="checkbox" id="details">Show details</label>
      <span hidden id="options">${buttons}</span><output id="status">Ready</output></header>
    <main hidden>${distractor}${filler}<section>${markup}</section></main>
    <script>
    const main=document.querySelector('main'), options=document.querySelector('#options');
    let pending = Promise.resolve();
    document.addEventListener('change', event => {
      if (!event.isTrusted) return;
      const open = event.target.type === 'checkbox';
      const action = open ? (event.target.checked ? 'open' : 'close') : event.target.value;
      if (open) {
        options.hidden = !event.target.checked;
        const reveal = () => main.hidden = options.hidden;
        ${!control && n === 5 ? 'setTimeout(reveal, 120)' : 'reveal()'};
      }
      pending = pending.then(async () => {
        const response = await fetch('/event', { method:'POST', body:JSON.stringify([action,innerHeight,scrollY]) });
        document.querySelector('#status').textContent = await response.text();
      });
    });
    </script>`;
  return { html, label, value, expected, options, goal, find:terms.join(' | '), control };
}

// The scripted policy sees only the public provider request. It has no
// access to the fixture, event log, control arm or expected answer.
export function decide({ state, questions }) {
  const choices = Object.entries(questions.action.criteria);
  const option = prefix => choices.find(([, text]) => text.startsWith(prefix))?.[0];
  const [, label, threshold, low, high] = state.goal.match(/If (.+) is at most (\d+) choose (\w+), otherwise choose (\w+)\./);
  const sources = [state.page.page.text, ...(state.page.find?.matches.map(item => item.text) ?? [])];
  const pattern = new RegExp(label + '[:|\\s]+\\$?(\\d+)\\b');
  const number = sources.map(text => pattern.exec(text)?.[1]).find(v => v !== undefined);
  const target = number === undefined ? null : Number(number) <= Number(threshold) ? low : high;
  const choice = option('Check "Show details"') ?? (target ? option(`Click "${target}"`) : null) ??
    option('Scroll down') ?? option('Wait ') ?? option('UNABLE');
  assert(choice);
  const action = choices.find(([id]) => id === choice)[1].split(' ')[0].toLowerCase();
  const probabilities = Object.fromEntries(choices.map(([id]) => [id, Number(id === choice)]));
  const response = { model:'nimble-latest', usage:{ input_tokens:1, output_tokens:1 },
    answers:{ action:{ type:'choice', choice, confidence:1, probabilities } } };
  return { action, response };
}
