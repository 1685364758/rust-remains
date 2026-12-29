import { openSaves } from "./saves.js";
import { bootSize, download, openPacks } from "./packs.js";
import "./audio.js";

const canvas = document.querySelector("#game");
const boot = document.querySelector("#boot");
const amount = document.querySelector("#amount");
const bar = document.querySelector("#bar");
const label = document.querySelector("#label");
const status = {
    zh: ["载入中", "正在准备主菜单", "需要支持 WebGPU 的 64 位浏览器。请通过本机地址或 HTTPS 打开。"],
    ru: ["Загрузка", "Подготовка главного меню", "Нужен 64-битный браузер с WebGPU. Используйте localhost или HTTPS."],
    en: ["Loading", "Preparing main menu", "Use a 64-bit browser with WebGPU on localhost or HTTPS."],
};
const [loading, preparing, unavailable] = status[navigator.language.split("-")[0]] ?? status.en;
// Give the browser a task boundary. A resolved promise only drains microtasks.
globalThis.remainsYield = () => globalThis.scheduler?.yield?.()
    ?? new Promise(resolve => setTimeout(resolve, 0));

const assets = new Map();
const settingsKey = "rust-remains/settings";
let failed = false;

globalThis.remainsAsset = path => assets.get(path);
globalThis.readSettings = () => {
    const encoded = localStorage.getItem(settingsKey);
    return encoded ? Uint8Array.from(atob(encoded), c => c.charCodeAt(0)) : undefined;
};
globalThis.writeSettings = bytes => localStorage.setItem(settingsKey, btoa(String.fromCharCode(...bytes)));
globalThis.remainsError = error => {
    if (failed) return;
    failed = true;
    console.error(error);
    label.textContent = "Rust Remains";
    amount.textContent = "";
    boot.querySelector("#message").textContent = String(error);
    document.body.append(boot);
};
globalThis.remainsReady = () => {
    bar.style.width = "100%";
    for (const key of assets.keys()) if (key.endsWith(".ttf") || key.endsWith(".strike")) assets.delete(key);
    // Let the renderer present the new title before uncovering its canvas.
    requestAnimationFrame(() => requestAnimationFrame(() => {
        if (!failed) boot.remove();
    }));
};

async function start() {
    if (!navigator.gpu || !await navigator.gpu.requestAdapter({ powerPreference: "high-performance" })) {
        throw Error(unavailable);
    }
    label.textContent = loading;
    const { default: files } = await import("./files.js");
    const total = Object.values(files).reduce((a, b) => a + b, bootSize);
    let received = 0;
    function advance(count) {
        received += count;
        const percent = Math.floor(100 * received / total) + "%";
        if (amount.textContent !== percent) bar.style.width = amount.textContent = percent;
    }
    const [module, binary] = await Promise.all([
        import("./remains.js"),
        WebAssembly.compileStreaming(fetch("./remains_bg.wasm")),
        openSaves(),
        openPacks(advance),
        ...Object.entries(files).map(async ([path, size]) => {
            assets.set(path, await download(path, size, advance));
        }),
    ]);
    label.textContent = preparing;
    amount.textContent = "";
    canvas.focus();
    await module.default({ module_or_path: binary });
}

canvas.addEventListener("contextmenu", event => event.preventDefault());
start().catch(globalThis.remainsError);
