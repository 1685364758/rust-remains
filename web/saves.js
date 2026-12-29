// Rust validates the save and decides which generation can become a backup.
// Keep the synchronous slot view unchanged until the whole transaction commits.
export async function openSaves(database = "rust-remains") {
    const db = await new Promise((resolve, reject) => {
        const request = indexedDB.open(database, 1);
        request.onupgradeneeded = () => request.result.createObjectStore("saves");
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
        request.onblocked = () => reject(new Error("Close other Rust Remains tabs and reload."));
    });
    db.onversionchange = () => db.close();
    const slots = new Map();
    await new Promise((resolve, reject) => {
        const tx = db.transaction("saves");
        tx.oncomplete = resolve;
        tx.onabort = () => reject(tx.error);
        const store = tx.objectStore("saves");
        for (let i = 0; i <= 10; ++i) {
            const name = `slot-${String(i).padStart(2, "0")}.rrsav`;
            const request = store.get(name);
            request.onsuccess = () => {
                if (request.result !== undefined) slots.set(name, request.result);
            };
        }
    });

    let writing = false;
    let writeError;
    let selection;
    let imported;
    globalThis.rrSaves = {
        read(name) {
            if (name.startsWith("import.")) {
                const bytes = imported;
                imported = undefined;
                return bytes;
            }
            const bytes = slots.get(name);
            if (bytes !== undefined && !(bytes instanceof Uint8Array)) {
                throw new Error("Invalid browser save record");
            }
            return bytes;
        },

        write(name, bytes, backup) {
            if (writing) throw new Error("Save already in progress");
            // wasm-bindgen lends a view of wasm memory only for this call.
            const next = bytes.slice();
            const previous = slots.get(name);
            const tx = db.transaction("saves", "readwrite", { durability: "strict" });
            writing = true;
            tx.onabort = () => {
                writeError ??= tx.error || new Error("Save transaction aborted");
                writing = false;
            };
            tx.oncomplete = () => {
                slots.set(name, next);
                writing = false;
            };
            const store = tx.objectStore("saves");
            const request = store.get(name);
            request.onsuccess = () => {
                const current = request.result;
                // Check in the same transaction. Another tab could have saved
                // a newer character or a single-life memorial since startup.
                if (current !== previous && !(current instanceof Uint8Array &&
                    current.length === previous?.length && current.every((v, i) => previous[i] === v))) {
                    writeError = new Error("Save changed in another tab. Reload to continue.");
                    tx.abort();
                    return;
                }
                if (current !== undefined) store.put(current, backup);
                store.put(next, name);
            };
        },

        committed() {
            if (writing) return false;
            if (writeError) {
                const error = writeError;
                writeError = undefined;
                throw error;
            }
            return true;
        },

        choose(label, limit) {
            const dialog = document.createElement("dialog");
            const input = document.createElement("input");
            input.type = "file";
            input.accept = ".rrsav,.sav";
            const cancel = document.createElement("button");
            cancel.textContent = "×";
            cancel.onclick = () => dialog.close();
            dialog.append(label, document.createElement("br"), input, cancel);
            let result;
            selection = imported = undefined;
            input.onchange = async () => {
                const file = input.files[0];
                if (!file) return;
                try {
                    const suffix = /\.(rrsav|sav)$/i.exec(file.name);
                    if (!suffix || file.size > limit) throw new Error("Invalid save file type or size");
                    const data = new Uint8Array(await file.arrayBuffer());
                    if (!dialog.open) return;
                    imported = data;
                    result = "import." + suffix[1].toLowerCase();
                } catch (error) {
                    if (!dialog.open) return;
                    result = error;
                }
                dialog.close();
            };
            input.oncancel = () => dialog.close();
            dialog.onclose = () => {
                selection = result;
                dialog.remove();
            };
            document.body.append(dialog);
            dialog.showModal();
            if (navigator.userActivation?.isActive) input.click();
        },

        selected() {
            const result = selection;
            selection = undefined;
            if (result instanceof Error) throw result;
            return result;
        },

        filename(label, name) {
            return prompt(label + "  (.rrsav / .sav)", name)?.trim() || undefined;
        },

        download(name, bytes) {
            const link = document.createElement("a");
            link.download = name;
            link.href = URL.createObjectURL(new Blob([bytes], { type: "application/octet-stream" }));
            link.click();
            setTimeout(() => URL.revokeObjectURL(link.href), 30000);
        },
    };
}
