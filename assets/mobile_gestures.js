/* Touch gestures for the phone shell: swipe up on the docked player opens the full song page and
 * swipe down from the top of that page closes it. Taps are left untouched. Implemented on raw
 * touch events because Android WebView fires pointercancel as soon as a scroll gesture starts. */
(function () {
  if (window.__owGestures) window.__owGestures();
  var start = null;

  function onStart(e) {
    if (!e.touches || e.touches.length !== 1) { start = null; return; }
    var t = e.touches[0];
    start = { x: t.clientX, y: t.clientY, ts: Date.now(), target: e.target };
  }

  function onEnd(e) {
    var s = start;
    start = null;
    if (!s) return;
    var t = e.changedTouches && e.changedTouches[0];
    if (!t) return;
    if (Date.now() - s.ts > 900) return;
    var dx = t.clientX - s.x;
    var dy = t.clientY - s.y;

    var fs = document.querySelector('.ow-fs-bg');
    if (fs) {
      // Only a downward swipe that starts on the fullscreen header closes the page; dragging
      // lyrics or the cover/scroll area must never dismiss it by accident.
      var onHeader = !!(s.target && s.target.closest && s.target.closest('[data-ow-fs-header]'));
      if (onHeader && dy > 48 && Math.abs(dx) < dy * 1.1) {
        var col = document.getElementById('ow-fs-collapse');
        if (col) col.click();
      }
      return;
    }

    var bar = document.querySelector('.ow-m-bar');
    if (!bar) return;
    var r = bar.getBoundingClientRect();
    if (s.y >= r.top - 24 && s.y <= r.bottom + 24 && dy < -45 && Math.abs(dx) < 75) {
      var open = bar.querySelector('[data-ow-open-player]');
      if (open) open.click();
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
  document.addEventListener('touchend', onEnd, { passive: true });
  window.__owGestures = function () {
    document.removeEventListener('touchstart', onStart);
    document.removeEventListener('touchend', onEnd);
    window.removeEventListener('resize', syncDockHeight);
    window.removeEventListener('orientationchange', syncDockHeight);
    if (ro) ro.disconnect();
    window.__owGestures = null;
  };
})();
