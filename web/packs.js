// Only the directory and boot pages are pinned permanently. A read keeps
// its own references while the terrain compositor yields to the browser.
import manifest from "./pages.js";

const packs = new Map();
const pending = new Map();
const recent = new Map();
const capacity = 48 * 1024 * 1024;
let used = 0;
let retry;

function reconnect(path, error) {
    console.warn(path, error);
    if (retry) return retry;
    retry = new Promise(resolve => {
        const button = document.createElement("button");
        button.id = "retry";
        button.textContent = {zh: "下载失败，点击重试", ru: "Повторить загрузку"}[navigator.language.split("-")[0]] ?? "Download failed. Retry";
        button.onclick = () => {
            button.remove();
            retry = undefined;
            resolve();
        };
        document.body.append(button);
    });
    return retry;
}

export async function download(path, size, advance) {
    for (;;) {
        let offset = 0;
        try {
            const response = await fetch(path);
            if (!response.ok) throw Error("HTTP " + response.status);
            const reader = response.body.getReader();
            const bytes = new Uint8Array(size);
            for (;;) {
                const { done, value } = await reader.read();
                if (done) break;
                bytes.set(value, offset);
                offset += value.length;
                advance?.(value.length);
            }
            if (offset !== size) throw Error("incomplete file");
            return bytes;
        } catch (error) {
            advance?.(-offset);
            await reconnect(path, error);
        }
    }
}

function request(page) {
    if (recent.has(page)) {
        const bytes = recent.get(page);
        recent.delete(page);
        recent.set(page, bytes);
        return bytes;
    }
    if (!pending.has(page)) {
        const job = download(page.url, page.size).then(bytes => {
            pending.delete(page);
            recent.set(page, bytes);
            used += bytes.length;
            while (used > capacity) {
                const oldest = recent.keys().next().value;
                recent.delete(oldest);
                used -= oldest.size;
            }
            return bytes;
        });
        pending.set(page, job);
    }
    return pending.get(page);
}

class Pages {
    constructor(pages, data = new Map()) {
        this.pages = pages;
        this.data = data;
        const last = pages.at(-1);
        this.length = last.start + last.size;
    }

    page(offset) {
        return this.pages.findLast(p => p.start <= offset);
    }

    async select(offsets) {
        // Copy offset information before an await can invalidate the WASM view.
        const pages = new Set(Array.from(offsets, at => this.page(at)));
        const selected = new Map();
        await Promise.all(Array.from(pages, async page => {
            selected.set(page, this.data.get(page) ?? await request(page));
        }));
        return new Pages(this.pages, selected);
    }

    subarray(start, end) {
        const page = this.page(start);
        return this.data.get(page).subarray(start - page.start, end - page.start);
    }
}

export const bootSize = Object.values(manifest).flat()
    .reduce((sum, p) => sum + (p.boot ? p.size : 0), 0);

export async function openPacks(advance) {
    const jobs = [];
    for (const [path, pages] of Object.entries(manifest)) {
        const pack = new Pages(pages);
        packs.set(path, pack);
        for (const page of pages) {
            if (page.boot) jobs.push(download(page.url, page.size, advance)
                .then(bytes => pack.data.set(page, bytes)));
        }
    }
    await Promise.all(jobs);
}

globalThis.remainsOpen = path => packs.get(path) ?? globalThis.remainsAsset(path);
