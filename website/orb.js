// The CliVoice orb, drawn the way the Windows app draws it. The colours, the
// cloud and its timing come from clivoice/src/overlay/compact.rs: change both.

const TAU = Math.PI * 2;
const clamp = (value, low = 0, high = 1) => Math.min(high, Math.max(low, value));
const smooth = value => value * value * (3 - 2 * value);

/** One column of the cloud: how high it reaches and its shade of blue. */
function cloudColumn(x, phase) {
  const drift = Math.sin(x * TAU - phase);
  const sky = 0.42 + 0.14 * drift;
  return { drift, red: 62 + 77 * sky, green: 141 + 65 * sky, blue: 232 + 18 * sky };
}

/** Follows a sound level: quick to rise, slow to fall. */
class VoiceLevel {
  target = 0;
  rate = 2.4;
  value = 0;
  phase = 0;

  step(seconds) {
    const time = this.target > this.value ? 0.095 : 0.29;
    this.value += (this.target - this.value) * (1 - Math.exp(-seconds / time));
    if (this.target === 0 && this.value < 0.002) this.value = 0;
    this.phase = (this.phase + seconds * (0.85 + 0.12 * this.rate) * this.value) % TAU;
  }

  get isMoving() {
    return this.value > 0 || this.target > 0;
  }
}

/** A round orb on a canvas. */
class OrbSurface {
  constructor(canvas) {
    this.canvas = canvas;
    this.context = canvas.getContext('2d');
    this.resize();
  }

  resize() {
    const size = Math.round(this.canvas.clientWidth * Math.min(window.devicePixelRatio || 1, 2));
    if (!size || size === this.size) return;
    this.size = size;
    this.canvas.width = this.canvas.height = size;
    this.image = this.context.createImageData(size, size);
    this.key = '';

    // The app's orb is 60 points wide, so its soft edge grows with the size.
    const scale = size / 60;
    const radius = size / 2 - 1.25;
    this.alpha = new Float32Array(size * size);
    this.highlight = new Float32Array(size * size);
    for (let y = 0; y < size; y += 1) {
      const sheen = (1 - (y + 0.5) / size) ** 2 * 0.28;
      for (let x = 0; x < size; x += 1) {
        const distance = Math.hypot(x + 0.5 - size / 2, y + 0.5 - size / 2) - radius;
        const alpha = clamp(0.5 - distance) * 0.945;
        this.alpha[y * size + x] = alpha;
        if (alpha) this.highlight[y * size + x] = Math.exp(-Math.max(0, distance / scale + 1.1) / 4.2) * sheen;
      }
    }
  }

  draw({ value, phase }) {
    if (!this.size) this.resize();
    const key = `${this.size} ${Math.round(value * 255)} ${Math.round(phase * 64)}`;
    if (!this.size || key === this.key) return;
    this.key = key;

    const { size, alpha, highlight, image } = this;
    const strength = 0.79 + 0.21 * value;
    const columns = Array.from({ length: size }, (_, x) => {
      const column = cloudColumn((x + 0.5) / size, phase);
      return { ...column, crest: 0.74 - value * (0.24 + 0.065 * column.drift) };
    });
    for (let y = 0, at = 0; y < size; y += 1) {
      for (let x = 0; x < size; x += 1, at += 1) {
        if (!alpha[at]) continue;
        const column = columns[x];
        const cloud = smooth(clamp(((y + 0.5) / size - column.crest + 0.22) / 0.44)) * strength;
        const shine = highlight[at];
        const mix = (pale, blue) => {
          const colour = pale + (blue - pale) * cloud;
          return colour + (255 - colour) * shine;
        };
        image.data[at * 4] = mix(248, column.red);
        image.data[at * 4 + 1] = mix(252, column.green);
        image.data[at * 4 + 2] = mix(255, column.blue);
        image.data[at * 4 + 3] = alpha[at] * 255;
      }
    }
    this.context.putImageData(image, 0, 0);
  }
}

/** The page background: the inside of the orb, and the voice leaving it as rings of dots. */
class Sky {
  static spacing = 15;
  static speed = 430;
  static samples = 60;

  constructor(cloud, dots) {
    this.cloud = cloud;
    this.dots = dots;
    this.cloudContext = cloud.getContext('2d');
    this.dotContext = dots.getContext('2d');
    // The browser enlarges this small picture, which keeps it soft and cheap.
    cloud.width = 96;
    cloud.height = 64;
    this.image = this.cloudContext.createImageData(96, 64);
    this.history = new Float32Array(Sky.samples * 5);
    this.owed = 0;
    this.resize();
  }

  resize() {
    const ratio = Math.min(window.devicePixelRatio || 1, 1.5);
    this.width = this.dots.clientWidth;
    this.height = this.dots.clientHeight;
    this.dots.width = this.width * ratio;
    this.dots.height = this.height * ratio;
    this.dotContext.setTransform(ratio, 0, 0, ratio, 0, 0);
  }

  /** Remember how loud it was, newest first. */
  listen(value, seconds) {
    this.owed += seconds * Sky.samples;
    const count = Math.min(Math.floor(this.owed), this.history.length);
    this.owed -= Math.floor(this.owed);
    if (!count) return;
    this.history.copyWithin(count, 0);
    this.history.fill(value, 0, count);
  }

  get isMoving() {
    return this.history.some(value => value > 0.02);
  }

  quiet() {
    this.history.fill(0);
  }

  /** Spoken dots fade out around the boxes in `calm`, so that text stays readable. */
  draw({ value, phase }, source, calm = []) {
    const { image, history } = this;
    for (let x = 0; x < 96; x += 1) {
      const column = cloudColumn(x / 96 * 0.72 + 0.44, phase);
      const crest = 0.66 - 0.15 * column.drift - value * 0.07;
      for (let y = 0; y < 64; y += 1) {
        const cloud = smooth(clamp((y / 64 - crest + 0.5) / 1.02)) * 0.8;
        const at = (y * 96 + x) * 4;
        image.data[at] = 248 + (column.red - 248) * cloud;
        image.data[at + 1] = 252 + (column.green - 252) * cloud;
        image.data[at + 2] = 255;
        image.data[at + 3] = 255;
      }
    }
    this.cloudContext.putImageData(image, 0, 0);

    const pen = this.dotContext;
    const last = history.length - 1;
    pen.clearRect(0, 0, this.width, this.height);
    const still = new Path2D();
    const spoken = new Path2D();
    for (let y = Sky.spacing / 2; y < this.height; y += Sky.spacing) {
      for (let x = Sky.spacing / 2; x < this.width; x += Sky.spacing) {
        // At rest, a few soft patches of dots stay, away from the middle.
        const patch = Math.sin(x * 0.0061 + 1.1) * Math.cos(y * 0.0078 - 0.5) + Math.abs(x / this.width - 0.5) - 0.62;
        let radius = clamp(patch * 2.6, 0, 1.35);
        let voice = 0;
        if (source) {
          const distance = Math.hypot(x - source.x, y - source.y);
          const age = Math.round((distance - source.radius) / Sky.speed * Sky.samples);
          if (age >= 0 && age <= last) voice = history[age] * 4.6 * Math.exp(-distance / 520);
          for (const box of voice > 0.3 ? calm : []) {
            const gap = Math.hypot(Math.max(box.left - x, x - box.right, 0), Math.max(box.top - y, y - box.bottom, 0));
            voice *= smooth(clamp((gap - 4) / 56));
          }
        }
        const path = voice > 0.3 ? spoken : still;
        radius = Math.max(radius, voice);
        if (radius > 0.3) {
          path.moveTo(x + radius, y);
          path.arc(x, y, radius, 0, TAU);
        }
      }
    }
    pen.fillStyle = 'rgb(255 255 255 / 72%)';
    pen.fill(still);
    pen.fillStyle = 'rgb(58 143 232 / 46%)';
    pen.fill(spoken);
  }
}

/** A stand-in for the loudness of someone speaking, `time` in seconds. */
function speechLevel(time) {
  const syllable = Math.max(0, Math.sin(time * 9.2 + Math.sin(time * 2.3) * 1.4));
  const word = 0.6 + 0.4 * Math.sin(time * 2.1 + 1.3);
  return Math.sin(time * 1.27 + 0.4) > -0.86 ? 0.2 + 0.8 * syllable * word : 0;
}
