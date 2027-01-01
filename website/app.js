const demoStages = [
  {
    key: 'listen',
    duration: 3400,
    status: 'Listening',
    request: 'Make the homepage headline shorter.',
    reply: 'I’ll tighten the headline and run the tests.',
    activity: 'Ready for your next instruction',
  },
  {
    key: 'work',
    duration: 3800,
    status: 'Agent working',
    request: 'Actually, keep the first line.',
    reply: 'I’ll keep it and shorten the rest.',
    activity: 'Editing the homepage',
  },
  {
    key: 'speak',
    duration: 3500,
    status: 'Agent speaking',
    request: 'How did the tests go?',
    reply: 'The headline is updated and the tests passed.',
    activity: 'Reading the summary aloud',
  },
];

const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
const demo = document.querySelector('.demo');
const stage = document.querySelector('.demo-stage');
const demoButtons = document.querySelectorAll('[data-demo-choice]');
const playButton = document.querySelector('#demo-play-button');
const playLabel = document.querySelector('#demo-play-label');
const progress = document.querySelector('.demo-progress');
const requestLine = document.querySelector('#demo-request');
const replyLine = document.querySelector('#demo-reply');
const activityLine = document.querySelector('#demo-result');
const demoAnnouncement = document.querySelector('#demo-announcement');
const stageStarts = [];
let demoDuration = 0;

for (const item of demoStages) {
  stageStarts.push(demoDuration);
  demoDuration += item.duration;
}

let currentStage = 0;
let elapsed = 0;
let playbackStart = 0;
let animationFrame = 0;
let playing = false;
let terminalAnimation;
const voicePreview = new CliVoicePreview(document.querySelector('.voice-preview'), {
  pause: pauseDemo,
  announce: message => { demoAnnouncement.textContent = message; },
  focusPlay: () => playButton.focus({ preventScroll: true }),
  reducedMotion,
});

function showDemoStage(index) {
  const preview = demoStages[index];
  currentStage = index;
  stage.dataset.demoStage = preview.key;
  voicePreview.setActivity(preview.key);
  requestLine.textContent = preview.request;
  replyLine.textContent = preview.reply;
  activityLine.textContent = preview.activity;
  demoAnnouncement.textContent = `${preview.status}. You said: ${preview.request} Codex replied: ${preview.reply}`;

  for (const button of demoButtons) {
    button.setAttribute('aria-pressed', String(button.dataset.demoChoice === preview.key));
  }

  terminalAnimation?.cancel();
  if (!reducedMotion.matches) {
    terminalAnimation = document.querySelector('.terminal-body').animate(
      [{ opacity: 0.65, transform: 'translateY(5px)' }, { opacity: 1, transform: 'translateY(0)' }],
      { duration: 240, easing: 'cubic-bezier(.2, .8, .2, 1)' },
    );
  }
}

function updateDemoProgress() {
  const position = reducedMotion.matches && elapsed < demoDuration ? stageStarts[currentStage] : elapsed;
  progress.style.setProperty('--demo-progress', String(position / demoDuration));
}

function syncPlayButton() {
  demo.toggleAttribute('data-playing', playing);
  voicePreview.setPlaying(playing);
  if (playing) {
    playLabel.textContent = 'Pause demo';
  } else if (elapsed === demoDuration) {
    playLabel.textContent = 'Replay demo';
  } else {
    playLabel.textContent = elapsed === 0 ? 'Play demo' : 'Resume demo';
  }
}

function pauseDemo() {
  playing = false;
  cancelAnimationFrame(animationFrame);
  syncPlayButton();
}

function playFrame(now) {
  elapsed = Math.min(demoDuration, now - playbackStart);
  const index = stageStarts.findLastIndex(start => elapsed >= start);
  if (index !== currentStage) showDemoStage(index);
  if (index === 0) {
    const activity = elapsed >= stageStarts[1] - 550 ? 'understood' : elapsed >= 550 ? 'hear' : 'listen';
    voicePreview.setActivity(activity);
  }
  voicePreview.draw(now);
  updateDemoProgress();

  if (elapsed === demoDuration) {
    pauseDemo();
  } else {
    animationFrame = requestAnimationFrame(playFrame);
  }
}

playButton.addEventListener('click', () => {
  if (playing) {
    pauseDemo();
    return;
  }

  if (elapsed === demoDuration) {
    elapsed = 0;
    showDemoStage(0);
    updateDemoProgress();
  }

  voicePreview.reopen();
  playing = true;
  playbackStart = performance.now() - elapsed;
  syncPlayButton();
  animationFrame = requestAnimationFrame(playFrame);
});

for (const button of demoButtons) {
  button.addEventListener('click', () => {
    const index = demoStages.findIndex(preview => preview.key === button.dataset.demoChoice);
    elapsed = stageStarts[index];
    pauseDemo();
    showDemoStage(index);
    voicePreview.reopen();
    updateDemoProgress();
  });
}

document.addEventListener('visibilitychange', () => {
  if (document.hidden && playing) pauseDemo();
});

if ('IntersectionObserver' in window) {
  const playbackObserver = new IntersectionObserver(([entry]) => {
    if (!entry.isIntersecting && playing) pauseDemo();
  });
  playbackObserver.observe(demo);
}

playButton.hidden = false;
progress.hidden = false;
document.querySelector('.demo-options').hidden = false;

const agentItems = document.querySelectorAll('.agent-list [data-talk]');
const agentCommand = document.querySelector('.agent-command');
const agentName = document.querySelector('#selected-agent');
const agentNote = document.querySelector('#selected-agent-note');
const talkCommand = document.querySelector('#selected-agent-command');
const agentAnnouncement = document.querySelector('#agent-announcement');
const agentCopy = agentCommand.querySelector('[data-copy]');
const agentButtons = [];

for (const [index, item] of agentItems.entries()) {
  const button = document.createElement('button');
  const name = item.textContent.trim();
  button.type = 'button';
  button.textContent = name;
  button.setAttribute('aria-pressed', String(index === 0));
  button.addEventListener('click', () => {
    agentName.textContent = name;
    agentNote.textContent = item.dataset.note || `Open a fresh ${name} session after setup.`;
    talkCommand.textContent = item.dataset.talk;
    agentCopy.textContent = 'Copy';
    agentAnnouncement.textContent = `Start talking in ${name} with ${item.dataset.talk}.`;
    for (const choice of agentButtons) {
      choice.setAttribute('aria-pressed', String(choice === button));
    }
  });
  agentButtons.push(button);
  item.replaceChildren(button);
}

agentCommand.hidden = false;

const platformButtons = document.querySelectorAll('[data-platform]');
const platformPanels = document.querySelectorAll('[data-platform-panel]');

for (const button of platformButtons) {
  button.addEventListener('click', () => {
    for (const panel of platformPanels) {
      panel.hidden = panel.dataset.platformPanel !== button.dataset.platform;
    }

    for (const item of platformButtons) {
      item.setAttribute('aria-pressed', String(item === button));
    }
  });
}

document.querySelector('[data-platform-panel="unix"]').hidden = true;
document.querySelector('.platform-picker').hidden = false;

async function copyText(text) {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // Local file previews can restrict access to the clipboard API.
    }
  }

  const previousFocus = document.activeElement;
  const field = document.createElement('textarea');
  field.value = text;
  field.className = 'sr-only';
  field.readOnly = true;
  document.body.append(field);
  field.select();

  try {
    if (!document.execCommand('copy')) {
      throw new Error('Clipboard unavailable');
    }
  } finally {
    field.remove();
    previousFocus?.focus({ preventScroll: true });
  }
}

const copyAnnouncement = document.querySelector('#copy-announcement');

for (const button of document.querySelectorAll('[data-copy]')) {
  const commands = document.getElementById(button.dataset.copy);
  let resetLabel;

  button.hidden = false;
  button.addEventListener('click', async () => {
    clearTimeout(resetLabel);

    try {
      await copyText(commands.textContent);
      button.textContent = 'Copied';
      copyAnnouncement.textContent = 'Setup commands copied.';
    } catch {
      const range = document.createRange();
      range.selectNodeContents(commands);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      button.textContent = 'Selected';
      copyAnnouncement.textContent = 'Setup commands selected. Use your keyboard shortcut to copy them.';
    }

    resetLabel = setTimeout(() => {
      button.textContent = 'Copy';
      copyAnnouncement.textContent = '';
    }, 2200);
  });
}

const header = document.querySelector('.site-header');
const navigation = document.querySelector('.site-nav');
const menuButton = document.querySelector('.menu-button');
const menuLabel = menuButton.querySelector('.menu-label');
const mobileNavigation = window.matchMedia('(max-width: 640px)');

function setMenuOpen(open) {
  header.dataset.menu = open ? 'open' : 'closed';
  menuButton.setAttribute('aria-expanded', String(open));
  menuLabel.textContent = open ? 'Close' : 'Menu';
}

menuButton.addEventListener('click', () => setMenuOpen(header.dataset.menu !== 'open'));
navigation.addEventListener('click', event => {
  if (event.target.closest('a')) setMenuOpen(false);
});
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && header.dataset.menu === 'open') {
    setMenuOpen(false);
    menuButton.focus();
  }
});
document.addEventListener('pointerdown', event => {
  if (header.dataset.menu === 'open' && !header.contains(event.target)) setMenuOpen(false);
});
mobileNavigation.addEventListener('change', () => setMenuOpen(false));
setMenuOpen(false);
menuButton.hidden = false;

const chapterLinks = [...navigation.querySelectorAll('a')];
const chapters = chapterLinks.map(link => document.getElementById(link.hash.slice(1)));
let activeChapter = -1;
let scrollFrame = 0;

function updateScrollEffects() {
  scrollFrame = 0;
  const page = document.documentElement;
  const distance = page.scrollHeight - page.clientHeight;
  const read = distance > 0 ? Math.min(1, Math.max(0, window.scrollY / distance)) : 0;
  const headerHeight = header.offsetHeight;
  const chapter = chapters.findLastIndex(section => section.getBoundingClientRect().top <= headerHeight + 96);
  header.style.setProperty('--page-progress', String(read));

  if (chapter !== activeChapter) {
    chapterLinks[activeChapter]?.removeAttribute('aria-current');
    chapterLinks[chapter]?.setAttribute('aria-current', 'location');
    activeChapter = chapter;
  }

  if (!reducedMotion.matches) {
    const bounds = stage.getBoundingClientRect();
    const offset = Math.max(-16, Math.min(16, (window.innerHeight / 2 - bounds.top - bounds.height / 2) * 0.045));
    stage.style.setProperty('--photo-offset', `${offset}px`);
  }
}

function scheduleScrollEffects() {
  if (!scrollFrame) scrollFrame = requestAnimationFrame(updateScrollEffects);
}

window.addEventListener('scroll', scheduleScrollEffects, { passive: true });
window.addEventListener('resize', scheduleScrollEffects);
reducedMotion.addEventListener('change', () => {
  if (reducedMotion.matches) terminalAnimation?.cancel();
  updateDemoProgress();
  voicePreview.draw(performance.now(), true);
  scheduleScrollEffects();
});
scheduleScrollEffects();

if ('IntersectionObserver' in window && !reducedMotion.matches) {
  const revealObserver = new IntersectionObserver(entries => {
    for (const entry of entries) {
      if (entry.isIntersecting) {
        entry.target.classList.remove('reveal-pending');
        revealObserver.unobserve(entry.target);
      }
    }
  }, { threshold: 0.1 });

  for (const element of document.querySelectorAll('[data-reveal]')) {
    if (element.getBoundingClientRect().top >= window.innerHeight) {
      element.classList.add('reveal-pending');
      revealObserver.observe(element);
    }
  }
}
