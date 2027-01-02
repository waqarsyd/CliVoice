// A working copy of the Windows orb: dock it to either side, open its controls,
// mute it, look through the voices. It makes and hears no sound.

class VoiceWidget extends EventTarget {
  static inset = 12;

  constructor(element, desktop, level) {
    super();
    this.element = element;
    this.desktop = desktop;
    this.orb = element.querySelector('.voice-orb');
    this.controls = element.querySelector('.voice-controls');
    this.surface = new OrbSurface(element.querySelector('canvas'));
    this.level = level;
    this.status = 'Listening';
    this.microphoneMuted = false;
    this.isWoken = false;
    this.speakerMuted = false;
    this.voice = 0;
    this.browsing = 0;

    for (let id = 0; id < 10; id += 1) element.querySelector('.voice-dots').append(document.createElement('i'));
    this.orb.addEventListener('click', () => this.open(this.controls.hidden));
    this.controls.addEventListener('click', event => this.press(event.target.closest('button')));
    element.addEventListener('keydown', event => {
      if (event.key !== 'Escape' || this.controls.hidden) return;
      this.open(false);
      this.orb.focus();
    });
    document.addEventListener('pointerdown', event => {
      if (!element.contains(event.target)) this.open(false);
    });
    this.followPointer();
    this.show();
  }

  get center() {
    const box = this.orb.getBoundingClientRect();
    return { x: box.left + box.width / 2, y: box.top + box.height / 2, radius: box.width / 2 };
  }

  /** During long work the microphone rests until its button wakes it. */
  get isResting() {
    return this.status === 'Working · mic off' && !this.isWoken;
  }

  setStatus(status) {
    this.status = status;
    this.isWoken = false;
    this.show();
  }

  open(isOpen) {
    this.controls.hidden = !isOpen;
    if (!isOpen) this.openPanel(null);
    this.show();
  }

  openPanel(name) {
    for (const panel of this.controls.querySelectorAll('[data-panel]')) panel.hidden = panel.dataset.panel !== name;
    // Open upwards if the panel would leave the desktop.
    const room = this.desktop.clientHeight - this.element.offsetTop;
    this.element.toggleAttribute('data-above', Boolean(name) && room < 190);
    this.panel = name;
  }

  press(button) {
    if (!button) return;
    const { control, step, decide } = button.dataset;
    if (control === 'status' || control === 'voice') {
      this.browsing = this.voice;
      this.openPanel(this.panel === control ? null : control);
    } else if (control === 'speaker') {
      this.speakerMuted = !this.speakerMuted;
    } else if (control === 'microphone') {
      if (this.isResting && !this.microphoneMuted) this.isWoken = true;
      else this.microphoneMuted = !this.microphoneMuted;
    } else if (control === 'end') {
      this.element.hidden = true;
      this.open(false);
      this.dispatchEvent(new Event('end'));
      return;
    } else if (step) {
      this.browsing = (this.browsing + Number(step) + 10) % 10;
    } else if (decide) {
      if (decide === 'use') this.voice = this.browsing;
      this.openPanel(null);
      this.controls.querySelector('[data-control="voice"]').focus();
    }
    this.show();
    this.dispatchEvent(new Event('change'));
  }

  reopen() {
    this.element.hidden = false;
    this.surface.resize();
    this.draw();
  }

  show() {
    const { controls, microphoneMuted, speakerMuted } = this;
    const status = microphoneMuted ? 'Microphone muted' : this.isWoken ? 'Agent working' : this.status;
    const set = (name, label, pressed) => {
      const button = controls.querySelector(`[data-control="${name}"]`);
      button.setAttribute('aria-label', label);
      button.title = label;
      if (pressed !== undefined) button.setAttribute('aria-pressed', String(pressed));
      else button.setAttribute('aria-expanded', String(this.panel === name));
    };
    set('status', 'Conversation status');
    set('voice', 'Choose voice');
    set('speaker', 'Mute speaker', speakerMuted);
    set('microphone', 'Mute microphone', microphoneMuted);
    controls.querySelector('.voice-status').textContent = status;
    controls.querySelector('.voice-name').textContent = `Voice ${this.browsing}`;
    controls.querySelectorAll('.voice-dots i').forEach((dot, id) => dot.toggleAttribute('data-on', id === this.browsing));

    const isOpen = !controls.hidden;
    this.orb.setAttribute('aria-expanded', String(isOpen));
    this.orb.setAttribute('aria-label', `${isOpen ? 'Close' : 'Open'} voice controls. ${status}`);
    this.orb.title = `${status}\nDrag to either side`;
    this.element.toggleAttribute('data-muted', microphoneMuted || speakerMuted);
    this.orb.querySelector('use').setAttribute('href', microphoneMuted ? '#icon-microphone' : '#icon-speaker');
  }

  draw() {
    if (!this.element.hidden) this.surface.draw(this.level);
  }

  /** Drag the orb, and let it settle at the nearest side. */
  followPointer() {
    let start = null;
    let dragged = false;
    this.orb.addEventListener('pointerdown', event => {
      if (event.button !== 0) return;
      start = { x: event.clientX, y: event.clientY };
      dragged = false;
      // A quick hand leaves the orb before the first move arrives.
      this.orb.setPointerCapture(event.pointerId);
    });
    this.orb.addEventListener('pointermove', event => {
      if (!start) return;
      const [x, y] = [event.clientX - start.x, event.clientY - start.y];
      if (!dragged && Math.hypot(x, y) < 5) return;
      if (!dragged) {
        dragged = true;
        this.open(false);
      }
      this.element.style.translate = `${x}px ${y}px`;
    });
    const drop = () => {
      if (start && dragged) this.dock();
      start = null;
    };
    this.orb.addEventListener('pointerup', drop);
    this.orb.addEventListener('pointercancel', drop);
    this.orb.addEventListener('click', event => {
      if (!dragged) return;
      dragged = false;
      event.stopImmediatePropagation();
    }, { capture: true });
  }

  dock() {
    const before = this.orb.getBoundingClientRect();
    const desktop = this.desktop.getBoundingClientRect();
    const middle = before.left + before.width / 2 - desktop.left;
    const top = Math.min(desktop.height - before.height - VoiceWidget.inset, Math.max(VoiceWidget.inset, before.top - desktop.top));
    this.element.dataset.edge = middle <= desktop.width / 2 ? 'left' : 'right';
    this.element.style.top = `${top}px`;
    this.element.style.bottom = 'auto';
    this.element.style.translate = 'none';
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const after = this.orb.getBoundingClientRect();
    this.element.animate(
      [{ translate: `${before.left - after.left}px ${before.top - after.top}px` }, { translate: '0 0' }],
      { duration: 260, easing: 'cubic-bezier(.16, 1, .3, 1)' },
    );
  }
}
