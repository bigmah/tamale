// The desktop app's hold on its document (see native.rs). In a browser the app is in the
// page and reads it as it goes; here the app runs outside the webview that draws it, so
// this keeps it told of what it would otherwise read (the window's size and focus, where
// the panes are, how far the chat is from its end, the prompt's selection), hands it the
// keys it answers anywhere while they can still be stopped, and does the few things only
// the document can.
(() => {
  const PROMPT = "input";
  const CODE = "review";
  // The boxes the app measures, and the scrollers it keeps at their end.
  const BOXES = ["main", "scroller", "kitchen", "art-list", "art-box", "rv-body", "rv-review"];
  const SCROLLERS = ["scroller"];
  let pointerInCode = false;

  const b64 = (text) => {
    const bytes = new TextEncoder().encode(text);
    let s = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(s);
  };

  // Tells the app `what`. With `wait`, the app has handled it by the time this returns, and
  // its answer comes back: Dioxus hands the app its own events the same way.
  const tell = (what, body, wait) => {
    try {
      const xhr = new XMLHttpRequest();
      xhr.open("POST", "/tamale/" + what, !wait);
      xhr.setRequestHeader("tamale-data", b64(JSON.stringify(body)));
      xhr.send();
      return wait ? JSON.parse(xhr.responseText || "{}") : {};
    } catch {
      return {};
    }
  };

  // What the app reads of the document, as it is now.
  const snapshot = () => {
    const boxes = {};
    for (const id of BOXES) {
      const e = document.getElementById(id);
      if (e) {
        const r = e.getBoundingClientRect();
        boxes[id] = [r.left, r.top, r.width, r.height];
      }
    }
    const gaps = {};
    const tops = {};
    for (const id of SCROLLERS) {
      const e = document.getElementById(id);
      if (e) {
        gaps[id] = e.scrollHeight - e.scrollTop - e.clientHeight;
        tops[id] = e.scrollTop;
      }
    }
    const prompt = document.getElementById(PROMPT);
    return {
      focus: document.hasFocus(),
      hidden: document.hidden,
      width: window.innerWidth,
      height: window.innerHeight,
      zone: -new Date().getTimezoneOffset(),
      boxes,
      gaps,
      tops,
      selection: prompt ? [prompt.selectionStart ?? 0, prompt.selectionEnd ?? 0] : [0, 0],
    };
  };
  // Before the app's own handlers see the event, so what they read is current.
  let told = null;
  const refresh = () => {
    const seen = snapshot();
    told = [seen.hidden, seen.focus, seen.zone];
    return tell("snapshot", seen, true);
  };
  // Whether the window can be seen, and has the focus, can change without an event the app
  // hears of (a webview isn't always told), and the app waits on them: checked now and then.
  // So is the clock's zone, which summer time and a journey change.
  setInterval(() => {
    const now = [document.hidden, document.hasFocus(), -new Date().getTimezoneOffset()];
    if (!told || now.some((is, i) => is !== told[i])) refresh();
  }, 1000);

  const keyOf = (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    const tag = target ? target.tagName.toLowerCase() : "";
    const code = document.getElementById(CODE);
    // In the code view, or on nothing in particular after the pointer last went down there.
    const inCode =
      !!target &&
      !!code &&
      (code.contains(target) ||
        ((tag === "body" || tag === "html") && pointerInCode && code.clientWidth > 0));
    const prompt = document.getElementById(PROMPT);
    return {
      key: ev.key,
      code: ev.code,
      meta: ev.metaKey,
      ctrl: ev.ctrlKey,
      alt: ev.altKey,
      shift: ev.shiftKey,
      composing: ev.isComposing,
      in_field: tag === "input" || tag === "textarea" || tag === "select",
      in_prompt: !!target && target.id === PROMPT,
      prompt_empty: !prompt || prompt.value === "",
      default_prevented: ev.defaultPrevented,
      in_code: inCode,
    };
  };

  window.addEventListener("keydown", refresh, true);
  // Last, once the field it was typed in has had it: the app says whether it took the key.
  window.addEventListener("keydown", (ev) => {
    if (tell("key", keyOf(ev), true).handled) ev.preventDefault();
  });
  document.addEventListener(
    "pointerdown",
    (ev) => {
      const code = document.getElementById(CODE);
      pointerInCode = !!code && ev.target instanceof Node && code.contains(ev.target);
      refresh();
    },
    true,
  );
  // Where each scroller is as of its last scroll: the piece of the conversation at the top
  // of what's showing and where that was, and how far the scroller was from its end.
  // `keepPlace` puts it back there once what's above has grown.
  const places = {};
  const mark = (id) => {
    const e = document.getElementById(id);
    if (!e) return;
    const box = e.getBoundingClientRect();
    let anchor = document.elementFromPoint(box.left + box.width / 2, box.top + 8);
    while (anchor && anchor.parentElement && anchor.parentElement.id !== "thread") {
      anchor = anchor.parentElement;
    }
    if (anchor?.parentElement?.id !== "thread") anchor = null;
    places[id] = {
      anchor,
      top: anchor ? anchor.getBoundingClientRect().top : 0,
      gap: e.scrollHeight - e.scrollTop,
      height: e.scrollHeight,
    };
  };
  document.addEventListener(
    "scroll",
    (ev) => {
      if (ev.target instanceof Element && SCROLLERS.includes(ev.target.id)) {
        mark(ev.target.id);
        refresh();
      }
    },
    true,
  );
  // File paths in replies (rendered by tamale, so not the app's own elements) open in the
  // code view. (Links leave for the browser: Dioxus sees to that.)
  document.addEventListener("click", (ev) => {
    const link = ev.target instanceof Element ? ev.target.closest(".pathlink") : null;
    if (!link) return;
    ev.stopPropagation();
    tell("event", { t: "path", path: link.getAttribute("data-path") ?? link.textContent ?? "" });
  });
  window.addEventListener("resize", () => {
    refresh();
    tell("event", { t: "media" });
  });
  window.addEventListener("focus", () => {
    refresh();
    tell("event", { t: "focus" });
  });
  window.addEventListener("blur", refresh);
  for (const name of ["visibilitychange", "online"]) {
    window.addEventListener(name, () => {
      refresh();
      tell("event", { t: "wake" });
    });
  }
  window.addEventListener("load", refresh);

  // When the window first had each of these, for `--check`: how long opening it takes.
  const opened = {};
  const FIRSTS = {
    pane: "#rail",
    sessions: "#sessions [data-id]",
    session: "#thread",
    entries: "#thread .msg, #thread .tools",
    live: "#conn.live",
  };
  const firsts = new MutationObserver(() => {
    for (const [name, selector] of Object.entries(FIRSTS)) {
      if (!(name in opened) && document.querySelector(selector)) opened[name] = Date.now();
    }
    if (Object.keys(opened).length === Object.keys(FIRSTS).length) firsts.disconnect();
  });
  firsts.observe(document, { childList: true, subtree: true, attributes: true, attributeFilter: ["class"] });

  // What the app asks of the document. An element that isn't drawn yet is waited for, a
  // little: the app's changes reach this document after it has made them.
  const whenThere = (find, f, tries = 40) => {
    const e = find();
    if (e) f(e);
    else if (tries > 0) requestAnimationFrame(() => whenThere(find, f, tries - 1));
  };
  const byId = (id) => () => document.getElementById(id);

  window.tamale = {
    refresh,
    opened,
    focus: (id) => whenThere(byId(id), (e) => e.focus()),
    blur: (id) => document.getElementById(id)?.blur(),
    blurActive: () => document.activeElement?.blur?.(),
    setStyle: (id, property, value) =>
      whenThere(byId(id), (e) =>
        value === null ? e.style.removeProperty(property) : e.style.setProperty(property, value),
      ),
    bodyClass: (name, on) => document.body?.classList.toggle(name, on),
    themeColor: (color) =>
      document.querySelector('meta[name="theme-color"]')?.setAttribute("content", color),
    focusCode: () =>
      whenThere(
        () => document.querySelector(`#${CODE} .pullspace`),
        (e) => {
          e.focus();
          pointerInCode = true;
        },
      ),
    scrollSelectorIntoView: (selector) =>
      document.querySelector(selector)?.scrollIntoView({ block: "start", behavior: "smooth" }),
    scrollToBottom: (id, smooth) =>
      whenThere(byId(id), (e) => {
        e.scrollTo({ top: e.scrollHeight, behavior: smooth ? "smooth" : "auto" });
        // A scroller already at its end doesn't scroll, so nothing else would say where it is.
        refresh();
      }),
    // Keeps what's showing in a scroller where it is while what's above it grows. The app
    // asks just before it puts more there, but its changes and its asking come separately:
    // whichever is here first, the place is the one marked at the last scroll, which
    // growing doesn't change.
    keepPlace: (id) => {
      const e = document.getElementById(id);
      if (!e) return;
      if (!places[id]) mark(id);
      const settle = () => {
        const was = places[id];
        if (!was) return true;
        let moved = 0;
        if (was.anchor && was.anchor.isConnected) {
          moved = was.anchor.getBoundingClientRect().top - was.top;
        } else if (e.scrollHeight !== was.height) {
          // What was at the top was redrawn: by how far it was from the end instead.
          moved = e.scrollHeight - was.gap - e.scrollTop;
        }
        if (Math.abs(moved) < 1) return false;
        e.scrollTop += moved;
        mark(id);
        refresh();
        return true;
      };
      if (settle()) return;
      const watch = new MutationObserver(() => {
        if (settle()) watch.disconnect();
      });
      watch.observe(e, { childList: true, subtree: true });
      setTimeout(() => watch.disconnect(), 1500);
    },
    scrollIntoView: (id, start) =>
      whenThere(byId(id), (e) =>
        e.scrollIntoView(start ? { block: "start", behavior: "smooth" } : { block: "nearest" }),
      ),
    autosize: (id) => {
      const e = document.getElementById(id);
      if (!e) return;
      e.style.height = "auto";
      e.style.height = Math.min(e.scrollHeight + 2, window.innerHeight * 0.4) + "px";
    },
    setCaret: (id, at) => {
      const e = document.getElementById(id);
      if (!e || typeof e.setSelectionRange !== "function") return;
      const end = at ?? e.value.length;
      e.setSelectionRange(end, end);
      if (at === null) e.scrollTop = e.scrollHeight;
    },
    setValue: (id, value) => {
      const e = document.getElementById(id);
      if (e && "value" in e && e.value !== value) e.value = value;
    },
    // Resolves once the element comes within 600px of the screen.
    visible: (id) =>
      new Promise((done) => {
        whenThere(byId(id), (e) => {
          const seen = new IntersectionObserver(
            (items, observer) => {
              if (items.some((i) => i.isIntersecting)) {
                observer.disconnect();
                done(true);
              }
            },
            { rootMargin: "600px 0px" },
          );
          seen.observe(e);
        });
      }),
    nextFrame: () => new Promise((done) => requestAnimationFrame(() => done(true))),
    // Reports what the window shows, for `--check`.
    check: () => {
      const q = (s) => document.querySelector(s);
      const text = (s, n) => (q(s)?.innerText ?? "").slice(0, n) || null;
      return {
        conn: q("#conn")?.className ?? null,
        thread: text("#thread", 160),
        artifact: text(".artifact .oui", 80),
        review: q("#review")?.className ?? null,
        pullspace: text("#review .pullspace", 120),
        sessions: text("#sessions", 400),
        stage: text("#placeholder", 200) ?? text("#frames-note", 200),
        problem: text("#rail-problem", 200),
        hub: text("#hub-problem", 200),
        opened,
        voice: !!navigator.mediaDevices?.getUserMedia,
        secure: window.isSecureContext,
        window: [window.innerWidth, window.innerHeight],
        layout: Object.fromEntries(
          ["#rail", "#stage", ".topbar", ".chat", "#review", ".composer", ".artifact", "#review .pullspace"].map((s) => {
            const e = q(s);
            if (!e) return [s, null];
            const r = e.getBoundingClientRect();
            const st = getComputedStyle(e);
            return [
              s,
              {
                x: Math.round(r.x),
                y: Math.round(r.y),
                w: Math.round(r.width),
                h: Math.round(r.height),
                bg: st.backgroundColor,
                fg: st.color,
                visible: st.visibility !== "hidden" && st.display !== "none" && +st.opacity > 0,
              },
            ];
          }),
        ),
      };
    },
  };

  // The microphone and the speaker, for the voice conversation: the microphone's samples
  // as they come, and 16-bit PCM played back to back. `send` goes to the app.
  window.tamale.audio = (send) => {
    let ctx;
    try {
      ctx = new AudioContext();
    } catch {
      send({ t: "none" });
      return null;
    }
    // It may be closed before this settles (no key, say), which rejects it.
    ctx.resume().catch(() => {});
    send({ t: "rate", rate: ctx.sampleRate });
    let stream = null;
    let proc = null;
    let sources = [];
    let playAt = 0;
    const bytes = (b64text) => Uint8Array.from(atob(b64text), (c) => c.charCodeAt(0));
    return {
      async mic() {
        if (!navigator.mediaDevices?.getUserMedia) {
          return send({ t: "mic", error: "unavailable" });
        }
        try {
          stream = await navigator.mediaDevices.getUserMedia({
            audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
          });
        } catch (e) {
          return send({ t: "mic", error: e?.name === "NotAllowedError" ? "denied" : String(e?.message ?? e) });
        }
        const source = ctx.createMediaStreamSource(stream);
        // 4096 frames is under 100 ms.
        proc = ctx.createScriptProcessor(4096, 1, 1);
        const silent = ctx.createGain();
        silent.gain.value = 0;
        source.connect(proc);
        proc.connect(silent);
        silent.connect(ctx.destination);
        proc.onaudioprocess = (ev) => {
          const data = ev.inputBuffer.getChannelData(0);
          const raw = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
          let s = "";
          for (let i = 0; i < raw.length; i += 0x8000) {
            s += String.fromCharCode.apply(null, raw.subarray(i, i + 0x8000));
          }
          send({ t: "samples", data: btoa(s) });
        };
        send({ t: "mic" });
      },
      play(pcm, rate) {
        const raw = bytes(pcm);
        const frames = raw.length >> 1;
        if (!frames) return;
        const buffer = ctx.createBuffer(1, frames, rate);
        const out = buffer.getChannelData(0);
        const view = new DataView(raw.buffer);
        for (let i = 0; i < frames; i++) out[i] = view.getInt16(i * 2, true) / 32768;
        const source = ctx.createBufferSource();
        source.buffer = buffer;
        source.connect(ctx.destination);
        const at = Math.max(ctx.currentTime + 0.02, playAt);
        source.start(at);
        playAt = at + buffer.duration;
        source.onended = () => {
          sources = sources.filter((s) => s !== source);
          if (!sources.length) send({ t: "ended" });
        };
        sources.push(source);
      },
      interrupt() {
        for (const source of sources) {
          source.onended = null;
          try {
            source.stop();
          } catch {}
        }
        sources = [];
        playAt = 0;
      },
      close() {
        this.interrupt();
        stream?.getTracks().forEach((track) => track.stop());
        stream = null;
        if (proc) {
          proc.onaudioprocess = null;
          proc.disconnect();
          proc = null;
        }
        if (ctx.state !== "closed") ctx.close().catch(() => {});
      },
    };
  };

  // Remote Macs (macs.rs). The app draws each Mac's picture over the page, in the box of the
  // element marked `data-mac` for it; this keeps the app told of where those boxes are while
  // the page that has them is shown: as they come and go, move, and change size. A picture
  // can't be cut to fit and nothing of the page is drawn over one, so a box that is partly
  // out of the room the boxes have (`data-mac-within`), or under something (a dialog), is
  // said to be nowhere. The size of the room the tiles have (`data-mac-room`) is told too:
  // the app lays them out to fit it.
  let macs = null;
  window.tamale.macs = (on) => {
    if (macs) {
      macs();
      macs = null;
    }
    if (!on) {
      tell("macs", { boxes: {} }, false);
      return;
    }
    let said = null;
    let due = false;
    let over = false;
    const measure = () => {
      due = false;
      if (over) return;
      const boxes = {};
      for (const e of document.querySelectorAll("[data-mac]")) {
        const r = e.getBoundingClientRect();
        if (r.width < 8 || r.height < 8) continue;
        const within = e.closest("[data-mac-within]");
        if (within) {
          const w = within.getBoundingClientRect();
          if (r.top < w.top - 0.5 || r.bottom > w.bottom + 0.5 || r.left < w.left - 0.5 || r.right > w.right + 0.5) continue;
        }
        const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        if (top !== e && !e.contains(top)) continue;
        boxes[e.dataset.mac] = [r.left, r.top, r.width, r.height];
      }
      // The room the tiles are laid out to fit is the one marked as it: a picture on a
      // machine's card in the pane has only the bounds it's kept within.
      const within = document.querySelector("[data-mac-room]");
      const room = within ? [within.clientWidth, within.clientHeight] : null;
      const now = JSON.stringify([boxes, room]);
      if (now === said) return;
      said = now;
      tell("macs", { boxes, room }, false);
    };
    const soon = () => {
      if (due) return;
      due = true;
      requestAnimationFrame(measure);
    };
    const sizes = new ResizeObserver(soon);
    const watched = new Set();
    const look = () => {
      for (const e of document.querySelectorAll("[data-mac], [data-mac-within], [data-mac-room]")) {
        if (!watched.has(e)) {
          watched.add(e);
          sizes.observe(e);
        }
      }
      for (const e of watched) {
        if (!e.isConnected) {
          watched.delete(e);
          sizes.unobserve(e);
        }
      }
      soon();
    };
    const changes = new MutationObserver(look);
    changes.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["data-mac", "class", "style"] });
    window.addEventListener("resize", soon);
    document.addEventListener("scroll", soon, true);
    macs = () => {
      over = true;
      changes.disconnect();
      sizes.disconnect();
      window.removeEventListener("resize", soon);
      document.removeEventListener("scroll", soon, true);
    };
    look();
  };
})();
