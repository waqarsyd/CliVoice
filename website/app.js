const $ = selector => document.querySelector(selector);
const $$ = selector => [...document.querySelectorAll(selector)];
const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const choose = (buttons, chosen) => buttons.forEach(button => button.setAttribute('aria-pressed', String(button === chosen)));

// ---------------------------------------------------------------- The voice

const level = new VoiceLevel();
const sky = new Sky($('#sky-cloud'), $('#sky-dots'));
const heroOrb = $('#hero-orb');
const heroSurface = new OrbSurface(heroOrb.querySelector('canvas'));
const voice = $('#voice');
voice.hidden = false;
const widget = new VoiceWidget(voice, $('#desktop'), level);
const stateLevel = new VoiceLevel();
const stateSurface = new OrbSurface($('#state-orb'));
const footerOrb = $('#footer-orb');
const footerSurface = new OrbSurface(footerOrb);

/** Each scene is a list of moments: until when, what the orb says, and who speaks. */
const scenes = [
  [[700, 'Listening'], [3300, 'Hearing you', 'user'], [4000, 'Got it']],
  [[2400, 'Agent speaking', 'agent'], [3800, 'Agent working']],
  [[2100, 'Hearing you', 'user'], [2600, 'Got it'], [4000, 'Agent speaking', 'agent']],
  [[3000, 'Working · mic off']],
  [[3000, 'Agent speaking', 'agent'], [4200, 'Listening']],
];
const greeting = 1500;
const lines = $$('#transcript [data-scene]');
const sceneButtons = $$('[data-go]');
const play = $('#play');
const demoLive = $('#demo-live');
let scene = null;
let sceneTime = 0;
let isPlaying = false;
let onlyThisScene = false;
let greetingTime = reducedMotion.matches ? greeting : 0;
let stateTime = Infinity;
let stateSpeaker = 'user';
let lastFrame = 0;
let frame = 0;

function showScene(index) {
  scene = index;
  sceneTime = 0;
  widget.setStatus(widget.status);
  choose(sceneButtons, sceneButtons[index]);
  for (const line of lines) {
    const step = Number(line.dataset.scene);
    line.toggleAttribute('data-later', index !== null && step > index);
    line.toggleAttribute('data-now', step === index);
  }
}

function moment() {
  return scene === null ? null : scenes[scene].find(([until]) => sceneTime < until) ?? scenes[scene].at(-1);
}

function showPlay() {
  $('#play-label').textContent = isPlaying ? 'Pause the demo' : scene === null ? 'Play the demo' : 'Resume the demo';
  play.toggleAttribute('data-playing', isPlaying);
  heroOrb.setAttribute('aria-label', isPlaying ? 'Pause the demo conversation' : 'Play the demo conversation');
}

function setPlaying(playing, oneScene = false) {
  isPlaying = playing;
  onlyThisScene = oneScene;
  if (playing) {
    greetingTime = greeting;
    if (scene === null) showScene(0);
    widget.reopen();
  }
  showPlay();
  wake();
}

/** How loud it is now, and whether anyone speaks at all. */
function loudness(seconds) {
  if (greetingTime < greeting) return speechLevel(greetingTime / 1000) * 0.8;
  const [, , speaker] = isPlaying ? moment() : [];
  if (speaker === 'user' && !widget.microphoneMuted || speaker === 'agent' && !widget.speakerMuted) return speechLevel(seconds);
  return 0;
}

function onScreen(element) {
  const box = element.getBoundingClientRect();
  return box.bottom > 0 && box.top < innerHeight && box.width > 0;
}

/** The voice spreads from whichever orb is in view. */
function source() {
  const orb = [heroOrb, widget.orb, footerOrb].find(onScreen);
  if (!orb) return null;
  const box = orb.getBoundingClientRect();
  return { x: box.left + box.width / 2, y: box.top + box.height / 2, radius: box.width / 2 };
}

/** Text that the dots must leave readable. */
const calmText = $$('.hero-lead, .section-lead, .scene-bar p, .fine-print');

function draw() {
  heroSurface.draw(level);
  widget.draw();
  stateSurface.draw(stateLevel);
  footerSurface.draw(level);
  sky.draw(level, source(), calmText.filter(onScreen).map(text => text.getBoundingClientRect()));
}

function tick(now) {
  frame = 0;
  const elapsed = Math.min(now - lastFrame, 80);
  // Thirty pictures a second are enough for something this soft.
  if (elapsed < 30) {
    frame = requestAnimationFrame(tick);
    return;
  }
  lastFrame = now;

  if (isPlaying) {
    sceneTime += elapsed;
    if (sceneTime >= scenes[scene].at(-1)[0]) {
      if (onlyThisScene) {
        setPlaying(false);
      } else if (scene === scenes.length - 1) {
        showScene(null);
        setPlaying(false);
        widget.setStatus('Listening');
        demoLive.textContent = 'The demo has ended.';
      } else {
        showScene(scene + 1);
      }
    }
  }
  greetingTime += elapsed;
  stateTime += elapsed;
  const current = moment();
  if (isPlaying && current[1] !== widget.status) widget.setStatus(current[1]);

  level.target = reducedMotion.matches ? 0 : loudness(now / 1000);
  level.rate = current?.[2] === 'agent' ? 6.2 : 7.8;
  level.step(elapsed / 1000);
  stateLevel.target = stateTime < 4200 && !reducedMotion.matches ? speechLevel(now / 1000) : 0;
  stateLevel.rate = stateSpeaker === 'agent' ? 6.2 : 7.8;
  stateLevel.step(elapsed / 1000);
  sky.listen(level.value, elapsed / 1000);
  draw();

  // Stop completely once everything is still.
  if (isPlaying || greetingTime < greeting || stateTime < 4200 || level.isMoving || stateLevel.isMoving || sky.isMoving) {
    frame = requestAnimationFrame(tick);
  } else {
    sky.quiet();
    draw();
  }
}

function wake() {
  if (frame || document.hidden) return;
  lastFrame = performance.now() - 33;
  frame = requestAnimationFrame(tick);
}

play.addEventListener('click', () => setPlaying(!isPlaying));
heroOrb.addEventListener('click', () => setPlaying(!isPlaying));
for (const button of sceneButtons) {
  button.addEventListener('click', () => {
    const index = Number(button.dataset.go);
    showScene(index);
    demoLive.textContent = lines.filter(line => Number(line.dataset.scene) === index).map(line => line.textContent).join(' ');
    setPlaying(true, true);
  });
}
widget.addEventListener('change', wake);
widget.addEventListener('end', () => {
  showScene(null);
  setPlaying(false);
  demoLive.textContent = 'The voice conversation has ended. Play the demo to bring the orb back.';
  play.focus({ preventScroll: true });
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    cancelAnimationFrame(frame);
    frame = 0;
  } else {
    wake();
  }
});
new IntersectionObserver(entries => {
  const visible = new Map(entries.map(entry => [entry.target, entry.isIntersecting]));
  if (isPlaying && visible.size && !onScreen(heroOrb) && !onScreen($('#demo'))) setPlaying(false);
}).observe($('#demo'));
let resizing = 0;
addEventListener('resize', () => {
  cancelAnimationFrame(resizing);
  resizing = requestAnimationFrame(() => {
    for (const surface of [heroSurface, widget.surface, stateSurface, footerSurface, sky]) surface.resize();
    draw();
  });
});

heroOrb.disabled = false;
play.hidden = false;
$('#scene-bar').hidden = false;
document.documentElement.toggleAttribute('data-ready', true);
draw();
wake();

// ------------------------------------------------------- What the orb shows

const states = {
  hearing: ['Hearing you', 'The glow rises and falls with your voice, so you can see that you’re being heard.', 'user'],
  speaking: ['Agent speaking', 'The same glow follows your agent’s voice. With headphones, speak up and it goes quiet.', 'agent'],
  resting: ['Working · mic off', 'On a long job the microphone rests. Spoken updates still come through. To wake it, open the orb and click the microphone.'],
  muted: ['Microphone muted', 'The input is closed until you open it again. Your agent can still talk to you.'],
};
const stateButtons = $$('[data-state]');
for (const button of stateButtons) {
  button.addEventListener('click', () => {
    const [name, text, speaker] = states[button.dataset.state];
    choose(stateButtons, button);
    $('#state-name').textContent = name;
    $('#state-text').textContent = text;
    $('#state-badge').hidden = button.dataset.state !== 'muted';
    $('#page-live').textContent = `${name}. ${text}`;
    stateSpeaker = speaker;
    stateTime = speaker ? 0 : Infinity;
    wake();
  });
}
$('#states').hidden = false;
const stateObserver = new IntersectionObserver(([entry]) => {
  if (!entry.isIntersecting) return;
  stateObserver.disconnect();
  stateTime = 0;
  wake();
}, { threshold: 0.6 });
stateObserver.observe($('#state-orb'));

// ------------------------------------------------------- Agents and setup

const agentButtons = [];
for (const item of $$('.agent-list li')) {
  const button = document.createElement('button');
  button.type = 'button';
  button.textContent = item.textContent;
  button.addEventListener('click', () => {
    choose(agentButtons, button);
    $('#talk-agent').textContent = button.textContent;
    $('#talk-command').textContent = item.dataset.talk;
    $('#talk-note').textContent = `After setup, open a new session and type this. ${item.dataset.note ?? ''}`.trim();
    $('#page-live').textContent = `In ${button.textContent}, type ${item.dataset.talk}.`;
  });
  agentButtons.push(button);
  item.replaceChildren(button);
}
choose(agentButtons, agentButtons[0]);
$('#talk-bar').hidden = false;

const platformButtons = $$('[data-platform]');
function showPlatform(button) {
  choose(platformButtons, button);
  for (const panel of $$('[data-platform-panel]')) panel.hidden = panel.dataset.platformPanel !== button.dataset.platform;
}
for (const button of platformButtons) button.addEventListener('click', () => showPlatform(button));
showPlatform(platformButtons[/Mac|Linux/.test(navigator.platform) ? 1 : 0]);
$('#platforms').hidden = false;

for (const button of $$('[data-copy]')) {
  const code = document.getElementById(button.dataset.copy);
  let reset = 0;
  button.hidden = false;
  button.addEventListener('click', async () => {
    clearTimeout(reset);
    try {
      await navigator.clipboard.writeText(code.textContent);
      button.textContent = 'Copied';
    } catch {
      // Without permission, select the text so that it can be copied by hand.
      getSelection().selectAllChildren(code);
      button.textContent = 'Selected';
    }
    $('#page-live').textContent = button.textContent;
    reset = setTimeout(() => { button.textContent = 'Copy'; }, 2000);
  });
}

// --------------------------------------------------------------- The header

const header = $('.site-header');
const menu = $('.menu-button');
function openMenu(isOpen) {
  header.toggleAttribute('data-open', isOpen);
  menu.setAttribute('aria-expanded', String(isOpen));
}
menu.hidden = false;
menu.addEventListener('click', () => openMenu(!header.hasAttribute('data-open')));
$('.site-nav').addEventListener('click', () => openMenu(false));
addEventListener('keydown', event => {
  if (event.key !== 'Escape' || !header.hasAttribute('data-open')) return;
  openMenu(false);
  menu.focus();
});
document.addEventListener('pointerdown', event => {
  if (!header.contains(event.target)) openMenu(false);
});
const showScrolled = () => header.toggleAttribute('data-scrolled', scrollY > 12);
addEventListener('scroll', showScrolled, { passive: true });
showScrolled();

// --------------------------------------------------------- The name at the end

const footerName = $('#footer-name');
let hasSpoken = false;

/** The last letters rise with the scroll, and reach their place where the page ends. */
function liftName() {
  if (reducedMotion.matches) return;
  const { top } = footerName.getBoundingClientRect();
  const end = footerName.parentElement.getBoundingClientRect().bottom;
  const lift = smooth(clamp(((innerHeight - top) / (end - top) - 0.3) / 0.65));
  footerName.style.setProperty('--lift', lift.toFixed(3));
  if (lift < 1 || hasSpoken || isPlaying) return;
  // The orb says hello once more when it has risen.
  hasSpoken = true;
  greetingTime = 0;
  wake();
}
addEventListener('scroll', liftName, { passive: true });
addEventListener('resize', liftName);
liftName();
