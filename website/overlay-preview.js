// Window geometry, activity labels and light field follow clivoice/src/overlay.rs.
const overlayActivities = {
  listen: { label: 'Listening', tint: [102, 157, 255], rate: 2.4, level: 0.08 },
  hear: { label: 'Hearing you', tint: [94, 231, 205], rate: 7.8, level: 0.72 },
  understood: { label: 'Got it', tint: [94, 231, 205], rate: 3.6, level: 0.35 },
  work: { label: 'Agent working', tint: [171, 151, 255], rate: 3.6, level: 0.12 },
  speak: { label: 'Agent speaking', tint: [112, 204, 255], rate: 6.2, level: 0.68 },
  muted: { label: 'Microphone muted', tint: [255, 120, 130], rate: 0.6, level: 0 },
};

class CliVoicePreview {
  constructor(element, { pause, announce, focusPlay, reducedMotion }) {
    this.element = element;
    this.pause = pause;
    this.announce = announce;
    this.focusPlay = focusPlay;
    this.reducedMotion = reducedMotion;
    this.activity = 'listen';
    this.playing = false;
    this.muted = false;
    this.pickerOpen = false;
    this.voice = 0;
    this.browsing = 0;
    this.scale = 1;
    this.phase = 0;
    this.intensity = overlayActivities.listen.level;
    this.lastFrame = 0;

    this.status = element.querySelector('.voice-state');
    this.picker = element.querySelector('.voice-picker');
    this.detail = element.querySelector('.voice-picker-detail');
    this.mic = element.querySelector('.voice-mic');
    this.person = element.querySelector('.voice-person');
    this.back = element.querySelector('.voice-back');
    this.close = element.querySelector('.voice-close');
    this.grip = element.querySelector('.voice-resize');
    this.dots = [];

    const canvas = element.querySelector('.voice-glow');
    this.glow = canvas.getContext('2d');
    this.surface = document.createElement('canvas');
    this.surface.width = 53;
    this.surface.height = 41;
    this.surfaceContext = this.surface.getContext('2d');
    if (this.surfaceContext) {
      this.pixels = this.surfaceContext.createImageData(this.surface.width, this.surface.height);
    }

    for (const control of [this.mic, this.person, this.close, this.grip]) control.hidden = false;
    this.bindControls();
    this.update();
  }

  bindControls() {
    this.mic.addEventListener('click', () => {
      this.pause();
      this.muted = !this.muted;
      this.update();
      this.announce(this.muted ? 'Microphone muted in the preview.' : 'Microphone unmuted in the preview.');
    });
    this.person.addEventListener('click', () => {
      this.pause();
      this.browsing = this.voice;
      this.pickerOpen = true;
      this.update();
      this.back.focus({ preventScroll: true });
    });
    this.back.addEventListener('click', () => this.finishPicker());
    this.element.querySelector('.voice-apply').addEventListener('click', () => {
      this.voice = this.browsing;
      this.finishPicker();
      this.announce(`Voice ${this.voice} selected in the preview.`);
    });
    this.element.querySelector('.voice-previous').addEventListener('click', () => this.browseVoice((this.browsing + 9) % 10));
    this.element.querySelector('.voice-next').addEventListener('click', () => this.browseVoice((this.browsing + 1) % 10));
    for (let index = 0; index < 10; index++) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'voice-dot';
      button.setAttribute('aria-label', `Voice ${index}`);
      button.addEventListener('click', () => this.browseVoice(index));
      this.element.querySelector('.voice-dots').append(button);
      this.dots.push(button);
    }
    this.close.addEventListener('click', () => {
      this.pause();
      this.element.hidden = true;
      this.announce('Voice window preview closed. Play the demo or select a stage to reopen it.');
      this.focusPlay();
    });
    this.element.addEventListener('keydown', event => {
      if (event.key === 'Escape' && this.pickerOpen) {
        event.stopPropagation();
        this.finishPicker();
      }
    });
    this.bindResize();
  }

  bindResize() {
    const resize = scale => {
      this.scale = Math.min(1, Math.max(0.5, scale));
      this.element.style.setProperty('--preview-scale', String(this.scale));
      this.grip.setAttribute('aria-label', `Resize voice window preview. Size ${Math.round(this.scale * 100)} percent. Use the arrow keys.`);
    };

    this.grip.addEventListener('keydown', event => {
      if (!['ArrowUp', 'ArrowDown', 'ArrowRight', 'ArrowLeft'].includes(event.key)) return;
      event.preventDefault();
      resize(this.scale + (['ArrowUp', 'ArrowRight'].includes(event.key) ? 0.05 : -0.05));
    });

    let drag;
    this.grip.addEventListener('pointerdown', event => {
      if (event.button !== 0) return;
      const { width, height } = this.element.getBoundingClientRect();
      drag = { x: event.clientX, y: event.clientY, width: width / this.scale, height: height / this.scale, scale: this.scale };
      this.grip.setPointerCapture(event.pointerId);
    });
    this.grip.addEventListener('pointermove', event => {
      if (!drag) return;
      const horizontal = (event.clientX - drag.x) / drag.width;
      const vertical = (event.clientY - drag.y) / drag.height;
      resize(drag.scale + (Math.abs(horizontal) >= Math.abs(vertical) ? horizontal : vertical));
    });
    this.grip.addEventListener('lostpointercapture', () => { drag = undefined; });
  }

  finishPicker() {
    this.pickerOpen = false;
    this.update();
    this.person.focus({ preventScroll: true });
  }

  browseVoice(index) {
    this.browsing = index;
    this.update();
    this.announce(`Previewing Voice ${index}.`);
  }

  reopen() {
    this.element.hidden = false;
    this.muted = false;
    this.pickerOpen = false;
    this.update();
  }

  setActivity(activity) {
    if (this.activity === activity) return;
    this.activity = activity;
    this.update();
  }

  setPlaying(playing) {
    this.playing = playing;
    this.lastFrame = 0;
    this.draw(performance.now(), true);
  }

  update() {
    const microphoneAction = this.muted ? 'Unmute microphone' : 'Mute microphone';
    this.mic.setAttribute('aria-pressed', String(this.muted));
    this.mic.setAttribute('aria-label', microphoneAction);
    this.mic.title = microphoneAction;
    this.person.setAttribute('aria-expanded', String(this.pickerOpen));
    this.person.title = `Choose voice. Now: voice ${this.voice}`;
    this.person.hidden = this.pickerOpen;
    this.picker.hidden = !this.pickerOpen;
    this.element.toggleAttribute('data-picker-open', this.pickerOpen);
    this.status.textContent = this.pickerOpen ? `Voice ${this.browsing}` : overlayActivities[this.muted ? 'muted' : this.activity].label;
    this.detail.textContent = this.muted ? 'Microphone muted' : 'Choose a voice';
    for (const [index, button] of this.dots.entries()) {
      button.setAttribute('aria-pressed', String(index === this.browsing));
    }
    this.draw(performance.now(), true);
  }

  draw(now, force = false) {
    if (!this.glow || !this.pixels || this.element.hidden) return;
    const moving = this.playing && !this.muted && !this.reducedMotion.matches;
    if (!force && (!moving || now - this.lastFrame < 32)) return;

    const mode = overlayActivities[this.muted ? 'muted' : this.activity];
    const dt = this.lastFrame ? Math.min(0.08, (now - this.lastFrame) / 1000) : 0;
    this.lastFrame = now;
    if (moving) {
      const tau = mode.level > this.intensity ? 0.035 : 0.15;
      this.intensity += (mode.level - this.intensity) * (1 - Math.exp(-dt / tau));
      this.phase += dt * (2 + mode.rate) * this.intensity;
    } else {
      this.intensity = mode.level;
    }
    this.paintGlow(mode.tint, this.reducedMotion.matches ? 0 : this.phase);
  }

  paintGlow(tint, phase) {
    const { width, height, data } = this.pixels;
    const strength = this.intensity;
    const cyanCenter = 0.48 + 0.14 * Math.sin(phase);
    const channel = (base, ambient, haze, glow, light, accent, ripple) =>
      base + ambient * haze + glow * (0.68 + 0.65 * strength) * (light * ripple + accent * 0.09);

    for (let column = 0; column < width; column++) {
      const x = column / (width - 1);
      const a = 0.5 + 0.5 * Math.sin(x * 9 + phase);
      const b = 0.5 + 0.5 * Math.cos(x * 14 - phase * 1.4);
      const spread = 0.125 + 0.046 * a + 0.036 * b + strength * (0.17 + 0.22 * a + 0.08 * b);
      const cyan = Math.exp(-(((x - cyanCenter) * 5) ** 2));
      const violet = x ** 3;
      const ripple = 0.76 + 0.24 * b;

      for (let row = 0; row < height; row++) {
        const y = row / (height - 1);
        const glow = Math.exp(-(((1 - y) / spread) ** 2));
        const haze = y ** 2 * (0.72 + 0.28 * b);
        const pixel = (row * width + column) * 4;
        data[pixel] = channel(17, 17 + 24 * violet, haze, glow, 41 + 101 * violet, tint[0], ripple);
        data[pixel + 1] = channel(18, 38, haze, glow, 80 + 57 * cyan - 24 * violet, tint[1], ripple);
        data[pixel + 2] = channel(22, 65, haze, glow, 148 + 16 * a, tint[2], ripple);
        data[pixel + 3] = 255;
      }
    }

    this.surfaceContext.putImageData(this.pixels, 0, 0);
    this.glow.drawImage(this.surface, 0, 0, this.glow.canvas.width, this.glow.canvas.height);
  }
}
