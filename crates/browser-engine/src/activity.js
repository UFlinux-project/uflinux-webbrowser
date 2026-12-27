// Installed before page scripts, independently of codec policy. Never send
// user input, URLs or media contents through the activity channel.
notify => {
  const media = new Set(), calls = new Set(), tracks = new Set(), contexts = new Set();
  let dirty = false, pending = 0, last = '', uncertain = false;
  // Chromium can pause muted autoplay as a consequence of WasHidden.
  // Preserve that player until the user gets back to it.
  let hiddenPlayback = false;
  addEventListener('visibilitychange', () => {
    hiddenPlayback = document.hidden && last !== 'idle';
  }, true);
  function update() {
    let state = 'idle';
    for (const m of media) {
      if (m.paused || m.ended) { media.delete(m); continue; }
      state = m instanceof HTMLVideoElement ? 'video' : 'audio';
      if (state === 'video') break;
    }
    if (state !== last) notify(last = state);
  }
  for (const type of ['play','playing','pause','ended','emptied']) {
    addEventListener(type, e => {
      if (e.target instanceof HTMLMediaElement) { media.add(e.target); update(); }
    }, true);
  }
  addEventListener('pagehide', () => notify('idle'));
  addEventListener('pageshow', () => { last = ''; update(); });
  for (const type of ['input','change','compositionstart']) addEventListener(type, () => { dirty = true; },true);
  function watchClass(key, set) {
    if (!window[key]) return;
    const wrapped = new Proxy(window[key], {construct(target, args, ctor) {
      const result = Reflect.construct(target,args,ctor);
      set.add(new WeakRef(result));
      return result;
    }});
    window[key] = wrapped;
    if (window[key] !== wrapped) uncertain = true;
  }
  try {
    watchClass('RTCPeerConnection', calls);
    watchClass('AudioContext', contexts);
    if (window.webkitRTCPeerConnection) watchClass('webkitRTCPeerConnection', calls);
    if (window.webkitAudioContext) watchClass('webkitAudioContext', contexts);
    function watchRequest(proto,method,stream) {
      if (!proto?.[method]) return;
      const wrapped = new Proxy(proto[method], {apply(target,self,args) {
        const promise = Reflect.apply(target,self,args);
        ++pending;
        promise.then(result => {
          if (stream) for (const track of result.getTracks()) tracks.add(new WeakRef(track));
          --pending;
        }, () => --pending);
        return promise;
      }});
      proto[method] = wrapped;
      if (proto[method] !== wrapped) uncertain = true;
    }
    for (const k of ['getUserMedia','getDisplayMedia']) watchRequest(window.MediaDevices?.prototype,k,true);
    watchRequest(window.Notification,'requestPermission',false);
  } catch { uncertain = true; }
  function any(set,predicate) {
    for (const ref of set) {
      const obj = ref.deref();
      if (!obj) set.delete(ref);
      else if (predicate(obj)) return true;
    }
    return false;
  }
  Object.defineProperty(window, '__uflinuxCheckIdle', {value(token) {
    if (!Number.isSafeInteger(token) || token < 1) return;
    update();
    if (hiddenPlayback || uncertain || pending || dirty || last !== 'idle' || window.onbeforeunload ||
        document.pictureInPictureElement || document.fullscreenElement ||
        any(calls,c => c.signalingState !== 'closed') ||
        any(tracks,t => t.readyState === 'live') || any(contexts,c => c.state === 'running')) return;
    for (const e of document.querySelectorAll('audio,video,input,textarea,select')) {
      if (e instanceof HTMLMediaElement) {if (!e.paused && !e.ended) return;}
      else if (e instanceof HTMLSelectElement) {if ([...e.options].some(o=>o.selected!==o.defaultSelected) && e.selectedIndex!==0) return;}
      else if (e.value!==e.defaultValue || e.checked!==e.defaultChecked) return;
    }
    notify(['safe', token, Math.round(scrollX), Math.round(scrollY)].join(':'));
  }});
  update();
}
