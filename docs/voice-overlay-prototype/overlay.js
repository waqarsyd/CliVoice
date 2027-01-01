"use strict";

const activityLabels = {
  idle: "Ready for your next request.",
  listening: "Listening for your request.",
  speaking: "Agent speaking.",
};

class FloatingVoiceOverlay {
  constructor(desktop, element, { onAdd, onShareScreen, onToggleMute, onClose }) {
    this.desktop = desktop;
    this.element = element;
    this.onAdd = onAdd;
    this.onShareScreen = onShareScreen;
    this.onToggleMute = onToggleMute;
    this.onClose = onClose;
    this.orb = element.querySelector(".orb");
    this.actions = element.querySelector(".voice-actions");
    this.add = element.querySelector('[data-action="add"]');
    this.share = element.querySelector('[data-action="share"]');
    this.mic = element.querySelector('[data-action="mute"]');
    this.context = element.querySelector(".context-options");
    this.picker = element.querySelector(".file-picker");
    this.announcement = desktop.querySelector("#overlay-announcement");
    this.frame = 0;
    this.drag = null;
    this.bindControls();
    this.reset();
    new ResizeObserver(() => {
      if (!this.drag) this.dock(this.edge, this.y);
    }).observe(desktop);
  }

  bindControls() {
    this.orb.addEventListener("pointerdown", event => this.startDrag(event));
    this.orb.addEventListener("pointermove", event => this.moveDrag(event));
    this.orb.addEventListener("pointerup", event => this.finishDrag(event));
    this.orb.addEventListener("pointercancel", event => this.finishDrag(event));
    this.orb.addEventListener("lostpointercapture", event => this.finishDrag(event));
    this.orb.addEventListener("click", event => {
      if (event.detail === 0) this.expand(!this.expanded);
    });
    this.orb.addEventListener("keydown", event => this.moveWithKeyboard(event));

    this.add.addEventListener("click", () => {
      this.openContext(this.context.hidden);
      this.onAdd({ open: !this.context.hidden });
    });
    this.context.querySelector(".attach-button").addEventListener("click", () => this.picker.click());
    this.picker.addEventListener("change", () => {
      const file = this.picker.files[0];
      if (!file) return;
      this.onAdd({ open: false, file });
      this.openContext(false);
      this.add.focus({ preventScroll: true });
      this.announce("Context file selected.");
    });
    this.share.addEventListener("click", () => {
      this.sharing = !this.sharing;
      this.refreshButtons();
      this.onShareScreen(this.sharing);
      this.announce(this.sharing ? "Screen sharing preview on." : "Screen sharing preview off.");
    });
    this.mic.addEventListener("click", () => {
      this.muted = !this.muted;
      this.refreshButtons();
      this.onToggleMute(this.muted);
      this.announce(this.muted ? "Microphone muted in the preview." : "Microphone unmuted in the preview.");
    });
    this.element.querySelector('[data-action="close"]').addEventListener("click", () => {
      this.expand(false);
      this.sharing = false;
      this.element.hidden = true;
      this.announce("Voice preview closed.");
      this.onClose();
    });

    document.addEventListener("pointerdown", event => {
      if (this.expanded && !this.element.contains(event.target)) this.expand(false);
      else if (!this.context.hidden && !this.context.contains(event.target) && !this.add.contains(event.target)) {
        this.openContext(false);
      }
    });
    document.addEventListener("keydown", event => {
      if (event.key !== "Escape" || !this.expanded) return;
      event.preventDefault();
      if (!this.context.hidden) {
        this.openContext(false);
        this.add.focus({ preventScroll: true });
      } else {
        this.expand(false);
        this.orb.focus({ preventScroll: true });
      }
    });
  }

  reset() {
    this.element.hidden = false;
    this.sharing = false;
    this.muted = false;
    this.dragged = false;
    this.picker.value = "";
    this.setActivity("listening");
    this.expand(false);
    this.refreshButtons();
    this.dock("right", (this.desktop.clientHeight - this.orb.offsetHeight) * 0.55);
    this.element.dataset.ready = "";
  }

  setActivity(activity) {
    if (!Object.hasOwn(activityLabels, activity)) return;
    this.element.dataset.activity = activity;
  }

  expand(open) {
    this.expanded = open;
    this.element.toggleAttribute("data-expanded", open);
    this.actions.inert = !open;
    this.orb.setAttribute("aria-expanded", String(open));
    this.label(this.orb, open ? "Collapse voice controls" : "Open voice controls", open ? "Collapse" : "Open controls");
    if (!open) this.openContext(false);
  }

  openContext(open) {
    this.context.hidden = !open;
    this.add.setAttribute("aria-expanded", String(open));
  }

  refreshButtons() {
    this.element.toggleAttribute("data-muted", this.muted);
    this.element.toggleAttribute("data-sharing", this.sharing);
    this.share.setAttribute("aria-pressed", String(this.sharing));
    this.label(this.share, this.sharing ? "Stop sharing screen" : "Share screen");
    this.mic.setAttribute("aria-pressed", String(this.muted));
    this.label(this.mic, this.muted ? "Unmute microphone" : "Mute microphone");
  }

  label(button, label, tooltip = label) {
    button.setAttribute("aria-label", label);
    button.querySelector(".tip").textContent = tooltip;
  }

  announce(message) {
    this.announcement.textContent = message;
  }

  bounds() {
    const inset = Number.parseFloat(getComputedStyle(this.desktop).getPropertyValue("--dock-inset"));
    const size = this.orb.offsetWidth;
    return {
      min: inset,
      maxX: Math.max(inset, this.desktop.clientWidth - size - inset),
      maxY: Math.max(inset, this.desktop.clientHeight - size - inset),
    };
  }

  position(x, y, bounds = this.bounds()) {
    this.x = Math.min(bounds.maxX, Math.max(bounds.min, x));
    this.y = Math.min(bounds.maxY, Math.max(bounds.min, y));
    this.element.style.setProperty("--overlay-x", `${this.x}px`);
    this.element.style.setProperty("--overlay-y", `${this.y}px`);
    this.element.toggleAttribute("data-panel-below", this.y < this.desktop.clientHeight / 2);
  }

  dock(edge, y, animate = false) {
    const bounds = this.bounds();
    this.edge = edge;
    this.element.dataset.edge = edge;
    this.element.toggleAttribute("data-snapping", animate);
    this.position(edge === "left" ? bounds.min : bounds.maxX, y, bounds);
  }

  startDrag(event) {
    if (event.button !== 0 || !event.isPrimary) return;
    this.dragged = false;
    this.element.removeAttribute("data-snapping");
    this.drag = {
      pointer: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      x: this.x,
      y: this.y,
      bounds: this.bounds(),
    };
    this.orb.setPointerCapture(event.pointerId);
  }

  moveDrag(event) {
    const drag = this.drag;
    if (!drag || event.pointerId !== drag.pointer) return;
    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    if (!this.dragged && Math.hypot(dx, dy) < 5) return;
    if (!this.dragged) {
      this.expand(false);
      this.element.dataset.dragging = "";
      this.dragged = true;
    }
    this.pending = { x: drag.x + dx, y: drag.y + dy };
    if (!this.frame) {
      this.frame = requestAnimationFrame(() => {
        this.frame = 0;
        this.position(this.pending.x, this.pending.y, drag.bounds);
      });
    }
  }

  finishDrag(event) {
    const drag = this.drag;
    if (!drag || event.pointerId !== drag.pointer) return;
    this.drag = null;
    if (!this.dragged) {
      // Handle a tap at pointer release. A later compatibility click must not toggle it again.
      if (event.type === "pointerup" && Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) < 5) {
        this.expand(!this.expanded);
      }
      return;
    }
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = 0;
    const middle = (drag.bounds.maxX + drag.bounds.min) / 2;
    const x = this.pending.x;
    const y = this.pending.y;
    this.position(x, y, drag.bounds);
    this.element.removeAttribute("data-dragging");
    // Establish the release position before starting the dock transition.
    this.element.getBoundingClientRect();
    const edge = x < middle ? "left" : "right";
    this.dock(edge, y, true);
    this.announce(`Docked to the ${edge} edge.`);
  }

  moveWithKeyboard(event) {
    const { key } = event;
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(key)) return;
    event.preventDefault();
    if (key === "ArrowLeft" || key === "ArrowRight") {
      const edge = key === "ArrowLeft" ? "left" : "right";
      this.dock(edge, this.y, true);
      this.announce(`Docked to the ${edge} edge.`);
    } else {
      this.dock(this.edge, this.y + (key === "ArrowUp" ? -24 : 24), true);
    }
  }
}

const desktop = document.querySelector(".desktop");
const resetButton = document.querySelector("#reset-preview");
const activityButtons = [...document.querySelectorAll("[data-activity-option]")];
const status = document.querySelector("#preview-status");
const context = document.querySelector("#preview-context");
let attachedFile = "";

const overlay = new FloatingVoiceOverlay(desktop, document.querySelector("#voice-overlay"), {
  onAdd({ file }) {
    if (file) attachedFile = file.name;
    renderPreview();
  },
  onShareScreen: renderPreview,
  onToggleMute: renderPreview,
  onClose() {
    attachedFile = "";
    renderPreview();
    resetButton.focus({ preventScroll: true });
  },
});

function renderPreview() {
  const ended = overlay.element.hidden;
  const activity = overlay.element.dataset.activity;
  status.textContent = ended ? "Voice session ended." : overlay.muted ? "Microphone muted." : activityLabels[activity];
  desktop.dataset.previewActivity = ended ? "ended" : overlay.muted ? "muted" : activity;
  const details = [overlay.sharing ? "Screen sharing on in preview" : "", attachedFile ? `Context: ${attachedFile}` : ""].filter(Boolean);
  context.textContent = details.join(" · ");
  context.hidden = ended || details.length === 0;
  resetButton.lastElementChild.textContent = ended ? "Start preview" : "Reset preview";
  for (const button of activityButtons) {
    button.disabled = ended;
    button.setAttribute("aria-pressed", String(button.dataset.activityOption === activity));
  }
}

for (const button of activityButtons) {
  button.addEventListener("click", () => {
    overlay.setActivity(button.dataset.activityOption);
    renderPreview();
  });
}

resetButton.addEventListener("click", () => {
  attachedFile = "";
  overlay.reset();
  renderPreview();
  overlay.orb.focus({ preventScroll: true });
});

renderPreview();
