/* Touch gestures for the phone shell.
 *
 * - Swipe up on the docked player opens the full song page.
 * - Swipe down from the fullscreen header closes it.
 * - Swipe left/right on the fullscreen page switches to the next/previous track.
 *
 * Implemented with raw touch events (including touchmove/touchcancel) because Android WebView
 * emits pointercancel as soon as it starts scrolling. Taps are left untouched, and controls such
 * as sliders never start a gesture. Direction is locked after a small slop so vertical lyric
 * scrolling and horizontal track swipes do not fight each other. */
(function () {
  if (window.__owGestures) window.__owGestures();

  var start = null;
  var suppressClickUntil = 0;
  var SLOP = 12;
  var SWIPE = 48;
  var TRACK_SWIPE = 56;
  var MAX_MS = 900;

  function closest(el, sel) {
    return el && el.closest ? el.closest(sel) : null;
  }

  function ignoredTarget(target) {
    return !!(closest(target, 'input, textarea, select, [role="slider"], [data-ow-no-swipe]'));
  }

  function gestureZone(target) {
    if (!target || ignoredTarget(target)) return null;
    var fs = document.querySelector('.ow-fs-bg');
    if (fs) {
      // While fullscreen is open only drags inside it count (drawers/dialogs above it are ignored).
      if (!fs.contains(target)) return null;
      return {
        type: 'fullscreen',
        header: !!closest(target, '[data-ow-fs-header]'),
        scroll: !!closest(target, '.ow-m-fs-scroll'),
        el: fs,
      };
    }
    var bar = closest(target, '.ow-m-bar');
    if (bar) return { type: 'dock', el: bar };
    return null;
  }

  function onStart(e) {
    if (!e.touches || e.touches.length !== 1) { start = null; return; }
    var t = e.touches[0];
    var zone = gestureZone(e.target);
    if (!zone) { start = null; return; }
    start = {
      x: t.clientX,
      y: t.clientY,
      ts: Date.now(),
      target: e.target,
      zone: zone,
      axis: null,
      moved: false,
    };
  }

  function lockAxis(s, dx, dy) {
    if (s.axis) return;
    if (Math.abs(dx) < SLOP && Math.abs(dy) < SLOP) return;
    s.moved = true;
    s.axis = Math.abs(dx) > Math.abs(dy) * 1.15 ? 'x' : 'y';
  }

  function onMove(e) {
    if (!start || !e.touches || e.touches.length !== 1) return;
    var t = e.touches[0];
    var dx = t.clientX - start.x;
    var dy = t.clientY - start.y;
    lockAxis(start, dx, dy);
    if (!start.axis) return;

    var zone = start.zone;
    if (zone.type === 'dock') {
      // Vertical drag on the dock belongs to the open-fullscreen gesture.
      if (start.axis === 'y' && e.cancelable) e.preventDefault();
      return;
    }
    if (zone.type === 'fullscreen') {
      if (start.axis === 'x') {
        // Horizontal drag anywhere on the fullscreen page is a track swipe.
        if (e.cancelable) e.preventDefault();
      } else if (zone.header && e.cancelable) {
        // Header owns the swipe-down-to-close gesture.
        e.preventDefault();
      }
      // Vertical drags inside the scroll area stay native (lyrics/short screens).
      return;
    }
  }

  function clickProxy(sel) {
    var el = document.querySelector(sel);
    if (!el) return false;
    el.click();
    return true;
  }

  function actionFor(s, dx, dy, dt) {
    if (dt > MAX_MS) return null;
    var ax = Math.abs(dx);
    var ay = Math.abs(dy);
    var zone = s.zone;
    if (zone.type === 'dock') {
      if (dy < -SWIPE && ay > ax * 1.15) return 'open-fullscreen';
      return null;
    }
    if (zone.type === 'fullscreen') {
      if (ax >= TRACK_SWIPE && ax > ay * 1.25) {
        return dx < 0 ? 'next' : 'previous';
      }
      if (zone.header && dy > SWIPE && ay > ax * 1.1) return 'close-fullscreen';
    }
    return null;
  }

  function perform(action) {
    var ran = false;
    if (action === 'open-fullscreen') {
      ran = clickProxy('.ow-m-bar [data-ow-open-player]');
    } else if (action === 'close-fullscreen') {
      ran = clickProxy('#ow-fs-collapse');
    } else if (action === 'next') {
      ran = clickProxy('[data-ow-swipe-next]');
    } else if (action === 'previous') {
      ran = clickProxy('[data-ow-swipe-prev]');
    }
    if (ran) suppressClickUntil = Date.now() + 280;
  }

  function onEnd(e) {
    var s = start;
    start = null;
    if (!s) return;
    var t = e.changedTouches && e.changedTouches[0];
    if (!t) return;
    var dx = t.clientX - s.x;
    var dy = t.clientY - s.y;
    var action = actionFor(s, dx, dy, Date.now() - s.ts);
    if (action) perform(action);
  }

  function onCancel() {
    start = null;
  }

  // A handled swipe must not also fire the button/link that happened to be under the finger.
  function onClickCapture(e) {
    if (Date.now() < suppressClickUntil) {
      suppressClickUntil = 0;
      e.preventDefault();
      e.stopPropagation();
    }
  }

  // Keep the queue/lyrics drawer above the real dock height (player bar + bottom navigation),
  // including large system fonts and landscape where the fixed CSS estimate is wrong.
  var ro = null;
  function syncDockHeight() {
    var player = document.querySelector('.ow-m-player');
    var nav = document.querySelector('.ow-m-nav');
    if (!player) return;
    var h = Math.ceil(player.getBoundingClientRect().height) +
      Math.ceil(nav ? nav.getBoundingClientRect().height : 0);
    if (h > 0) {
      document.documentElement.style.setProperty('--ow-m-bar-h', h + 'px');
    }
  }
  if (typeof ResizeObserver !== 'undefined') {
    ro = new ResizeObserver(syncDockHeight);
    var observed = [];
    function observeDock() {
      ['.ow-m-player', '.ow-m-nav'].forEach(function (sel) {
        var el = document.querySelector(sel);
        if (el && observed.indexOf(el) < 0) {
          ro.observe(el);
          observed.push(el);
        }
      });
      syncDockHeight();
    }
    observeDock();
  }
  window.addEventListener('resize', syncDockHeight);
  window.addEventListener('orientationchange', syncDockHeight);
  syncDockHeight();

  document.addEventListener('touchstart', onStart, { passive: true });
  document.addEventListener('touchmove', onMove, { passive: false });
  document.addEventListener('touchend', onEnd, { passive: true });
  document.addEventListener('touchcancel', onCancel, { passive: true });
  document.addEventListener('click', onClickCapture, true);
  window.__owGestures = function () {
    document.removeEventListener('touchstart', onStart);
    document.removeEventListener('touchmove', onMove);
    document.removeEventListener('touchend', onEnd);
    document.removeEventListener('touchcancel', onCancel);
    document.removeEventListener('click', onClickCapture, true);
    window.removeEventListener('resize', syncDockHeight);
    window.removeEventListener('orientationchange', syncDockHeight);
    if (ro) ro.disconnect();
    window.__owGestures = null;
  };
})();
