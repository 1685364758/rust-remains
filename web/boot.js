import { openSaves } from "./saves.js";
import { bootSize, download, openPacks, reconnect } from "./packs.js";
import "./audio.js";
import "./input.js";

const canvas = document.querySelector("#game");
const boot = document.querySelector("#boot");
const amount = document.querySelector("#amount");
const bar = document.querySelector("#bar");
const label = document.querySelector("#label");
const bytes = document.querySelector("#bytes");
const status = {
    zh: ["正在检查图形支持", "正在读取启动资源", "已读取", "正在编译游戏", "正在启动引擎",
        "正在准备主菜单", "正在绘制首帧", "载入完成", "需要支持 WebGPU 的 64 位浏览器。请通过本机地址或 HTTPS 打开。"],
    ru: ["Проверка WebGPU", "Загрузка ресурсов", "Прочитано", "Компиляция игры", "Запуск движка",
        "Подготовка главного меню", "Отрисовка первого кадра", "Загрузка завершена", "Нужен 64-битный браузер с WebGPU. Используйте localhost или HTTPS."],
    en: ["Checking WebGPU", "Loading game files", "Read", "Compiling game", "Starting engine",
        "Preparing main menu", "Drawing first frame", "Ready", "Use a 64-bit browser with WebGPU on localhost or HTTPS."],
};
const [checking, loading, read, compiling, starting, preparing, drawing, ready, unavailable] =
    status[navigator.language.split("-")[0]] ?? status.en;
// Give the browser a task boundary. A resolved promise only drains microtasks.
globalThis.remainsYield = () => globalThis.scheduler?.yield?.()
    ?? new Promise(resolve => setTimeout(resolve, 0));

const assets = new Map();
const settingsKey = "rust-remains/settings";
let failed = false;
let progress = -1;

// Only file reads have a measurable fraction. The rest advances on startup events.
function stage(percent, text) {
    if (failed || percent <= progress) return;
    progress = percent;
    if (text) label.textContent = text;
    amount.textContent = percent + "%";
    bar.style.transform = `scaleX(${percent / 100})`;
}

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
    amount.textContent = bytes.textContent = "";
    boot.classList.add("done");
    boot.querySelector("#message").textContent = String(error);
    document.body.append(boot);
};
globalThis.remainsReady = () => {
    stage(95, drawing);
    for (const key of assets.keys()) if (key.endsWith(".ttf") || key.endsWith(".strike")) assets.delete(key);
    // Let the renderer present the new title before uncovering its canvas.
    requestAnimationFrame(() => {
        boot.classList.add("done");
        stage(100, ready);
        requestAnimationFrame(() => {
            if (!failed) boot.remove();
        });
    });
};

async function compile(path, size, advance) {
    for (let attempt = 0; ; attempt++) {
        let offset = 0;
        try {
            const response = await fetch(path);
            if (!response.ok) throw Error(`WASM HTTP ${response.status}`);
            // Count decoded bytes in the compiler's stream without buffering a second copy.
            const stream = response.body.pipeThrough(new TransformStream({
                transform(chunk, controller) {
                    offset += chunk.byteLength;
                    advance(chunk.byteLength);
                    controller.enqueue(chunk);
                },
                flush() {
                    if (offset !== size) throw Error("incomplete WASM");
                },
            }));
            return await WebAssembly.compileStreaming(new Response(stream, {
                headers: {"Content-Type": "application/wasm"},
            }));
        } catch (error) {
            if (error instanceof WebAssembly.CompileError) throw error;
            advance(-offset);
            await reconnect(path, error, attempt);
        }
    }
}

async function start() {
    stage(0, checking);
    if (!navigator.gpu || !await navigator.gpu.requestAdapter({ powerPreference: "high-performance" })) {
        throw Error(unavailable);
    }
    stage(5, loading);
    const { default: files, wasmSize, urls = {} } = await import("./files.js");
    // The static host can share unchanged binaries between releases.
    const resolve = globalThis.remainsUrl = path => urls[path] ?? path;
    const total = Object.values(files).reduce((a, b) => a + b, bootSize + wasmSize);
    const totalMiB = (total / 1048576).toFixed(1);
    let received = 0;
    let shown = -1;
    function advance(count) {
        received += count;
        // Failed downloads rewind their byte count for retries.
        if (failed || received <= shown) return;
        shown = received;
        if (received === total) {
            bytes.textContent = `${read} ${totalMiB} MiB`;
            stage(50, compiling);
        } else {
            const detail = `${read} ${(received / 1048576).toFixed(1)} / ${totalMiB} MiB`;
            if (bytes.textContent !== detail) bytes.textContent = detail;
            stage(5 + Math.floor(45 * received / total));
        }
    }
    const [module, binary] = await Promise.all([
        import("./remains.js"),
        compile(resolve("remains_bg.wasm"), wasmSize, advance),
        openSaves(),
        openPacks(advance),
        ...Object.entries(files).map(async ([path, size]) => {
            assets.set(path, await download(resolve(path), size, advance));
        }),
    ]);
    stage(65, starting);
    // The synchronous part of WASM startup can occupy the main thread for a second.
    await new Promise(resolve => requestAnimationFrame(() => setTimeout(resolve, 0)));
    if (!document.querySelector("dialog[open]")) canvas.focus();
    await module.default({ module_or_path: binary });
    stage(80, preparing);
}

canvas.addEventListener("contextmenu", event => event.preventDefault());
start().catch(globalThis.remainsError);
