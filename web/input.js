// The native input owns the OS text session. Only the game draws and edits the name.
const canvas = document.getElementById("game");
const input = document.createElement("input");
input.autocomplete = "off";
input.autocapitalize = "off";
input.spellcheck = false;
input.tabIndex = -1;
input.setAttribute("aria-label", "角色名");
input.style.cssText = "position:fixed;width:1em;height:1em;font-size:16px;opacity:0;pointer-events:none";
let composing = false;
let pending = "";
let shortcut = false;

canvas.addEventListener("pointerdown", event => {
    // Only anchor the candidate window. A click never enables text input.
    input.style.left = event.clientX + "px";
    input.style.top = event.clientY + "px";
});

// winit normally ends name editing when the canvas blurs. Keep it focused
// across the internal transfer, but report real focus loss (e.g. Alt+P).
canvas.addEventListener("blur", event => {
    if (event.relatedTarget === input) event.stopImmediatePropagation();
}, true);
input.onblur = event => {
    input.remove();
    input.value = pending = "";
    composing = false;
    if (event.relatedTarget !== canvas) canvas.dispatchEvent(new FocusEvent("blur"));
};

function toggle(event) {
    if (event.target !== canvas && event.target !== input) return;
    if (event.code !== "KeyI") return;
    if (!shortcut && (!event.altKey || event.ctrlKey || event.shiftKey || event.metaKey)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    shortcut = event.type === "keydown";
    if (!shortcut || event.repeat) return;
    if (event.target === input) {
        canvas.focus({ preventScroll: true });
    } else {
        document.body.append(input);
        input.focus({ preventScroll: true });
    }
}
window.addEventListener("keydown", toggle, true);
window.addEventListener("keyup", toggle, true);
window.addEventListener("blur", () => shortcut = false);

function press(code, key = "Unidentified") {
    canvas.dispatchEvent(new KeyboardEvent("keydown", { code, key }));
    canvas.dispatchEvent(new KeyboardEvent("keyup", { code, key }));
}

function type(text) {
    if (document.activeElement !== input) return;
    let count = 0;
    for (const key of text) {
        if (/\p{Cc}/u.test(key)) continue;
        press("Unidentified", key);
        if (++count === 32) break;
    }
}

function commit() {
    type(input.value);
    input.value = "";
}
input.addEventListener("compositionstart", () => composing = true);
input.addEventListener("compositionend", () => {
    composing = false;
    commit();
});
input.oninput = event => {
    if (!composing && !event.isComposing) commit();
};

input.onpaste = event => {
    event.preventDefault();
    if (!composing) pending = event.clipboardData.getData("text/plain");
};

const editingKeys = ["ArrowLeft", "ArrowRight", "Home", "End", "Backspace", "Delete"];
input.onkeydown = event => {
    if (composing || event.isComposing || event.keyCode === 229) return;
    if (event.key === "Control") {
        canvas.dispatchEvent(new KeyboardEvent("keydown", event));
        return;
    }
    if (event.key === "Escape" || event.key === "Enter") {
        canvas.focus({ preventScroll: true });
    } else if (!editingKeys.includes(event.code) && !(event.ctrlKey && event.code === "KeyA")) {
        return;
    }
    event.preventDefault();
    press(event.code);
};
input.onkeyup = event => {
    if (event.key === "Control" || event.key === "Alt") {
        canvas.dispatchEvent(new KeyboardEvent("keyup", event));
    }
    // The game's input system ignores characters until it has seen Ctrl up.
    if (pending && !event.ctrlKey && !event.metaKey) {
        requestAnimationFrame(() => requestAnimationFrame(() => {
            type(pending);
            pending = "";
        }));
    }
};
