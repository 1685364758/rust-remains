// Both the Web Audio device and the first media element can need a gesture.
// The game canvas cancels pointerdown, suppressing the compatibility mousedown.
// Mouse input activates on press, touch and pen input on release.
function nextGesture(run) {
    const controller = new AbortController();
    const activate = event => {
        if (!event.isTrusted || navigator.userActivation?.isActive === false) return;
        controller.abort();
        run();
    };
    for (const type of ["keydown", "pointerdown", "pointerup"]) {
        window.addEventListener(type, activate, { capture: true, signal: controller.signal });
    }
    return controller;
}

globalThis.rrAudio = {
    unlock(open) {
        if (navigator.userActivation?.isActive) open();
        else nextGesture(open);
    },

    music(bytes, volume, plays) {
        const url = URL.createObjectURL(new Blob([bytes], { type: "audio/ogg; codecs=opus" }));
        const audio = new Audio(url);
        audio.volume = volume;
        audio.loop = plays === 0;
        let gesture;
        let stopped = false;

        function stop() {
            if (stopped) return;
            stopped = true;
            gesture?.abort();
            audio.onended = null;
            audio.pause();
            audio.removeAttribute("src");
            audio.load();
            URL.revokeObjectURL(url);
        }

        function play() {
            audio.play().catch(error => {
                if (stopped) return;
                if (error.name === "NotAllowedError") {
                    gesture = nextGesture(play);
                } else {
                    console.warn("Cannot play packed Opus track", error);
                    stop();
                }
            });
        }

        audio.onended = () => {
            if (--plays > 0) play();
            else stop();
        };
        play();

        return {
            set volume(value) { audio.volume = value; },
            stop,
        };
    },
};
