import { useCallback, useEffect, useRef, useState, type CSSProperties, type DragEvent, type KeyboardEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ArrowLeft, Camera, Check, ClipboardList, Copy, Eye, Grip, ImagePlus, Images,
  LayoutDashboard, Palette, Pause, Pipette, Play, Plus, Search, Trash2, X, type LucideIcon } from "lucide-react";
import "./PetTools.css";

type Page = "menu" | "color-menu" | "image-menu" | "colors" | "texts" | "held" | "recent";
type TextEntry = { id: string; text: string; createdAt: number };
type ColorEntry = TextEntry & { hex: string; ink: string };
type ImageEntry = { id: string; name: string; thumbnail: string; width: number; height: number; source: string; createdAt: number };
type History = { revision: number; texts: TextEntry[]; colors: ColorEntry[]; heldImages: ImageEntry[];
  recentImages: ImageEntry[]; monitoring: boolean; dropOnPet: boolean; captureError: string | null };
type Context = { darkMode: boolean; platform: string; anchor?: { side: string; y: number }; dropError?: string | null };
type EyeDropperWindow = Window & { EyeDropper?: new () => { open: () => Promise<{ sRGBHex: string }> } };
const native = "__TAURI_INTERNALS__" in window;
const emptyHistory: History = { revision: 0, texts: [], colors: [], heldImages: [], recentImages: [], monitoring: true, dropOnPet: false, captureError: null };
/** Keep in step with HELD_LIMIT in src-tauri/src/toolbox.rs. */
const HELD_LIMIT = 15;

function timeLabel(timestamp: number) {
  const date = new Date(timestamp);
  const today = date.toDateString() === new Date().toDateString();
  return `${today ? "Today" : date.toLocaleDateString(undefined, { month: "short", day: "numeric" })} · ${date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" })}`;
}

const pageTitles: Record<Page, string> = {
  menu: "A little help?", "color-menu": "Pick color", "image-menu": "Image holder",
  colors: "Colors picked", texts: "Clipboard history", held: "Hold images", recent: "Recent screenshots",
};

export default function PetTools() {
  const [page, setPage] = useState<Page>("menu");
  const pageRef = useRef(page);
  pageRef.current = page;
  const [history, setHistory] = useState<History>(emptyHistory);
  const [context, setContext] = useState<Context>({ darkMode: false, platform: "" });
  const [anchor, setAnchor] = useState({ side: "left", y: 350 });
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [dropActive, setDropActive] = useState(false);
  const [query, setQuery] = useState("");
  const picker = useRef<HTMLInputElement>(null);
  const surface = useRef<HTMLElement>(null);
  const nextPageNotice = useRef<typeof notice>(null);
  const dragOrigin = useRef<{ id: string; x: number; y: number } | null>(null);

  const refresh = useCallback(async () => {
    if (!native) return;
    const next = await invoke<History>("get_toolbox");
    setHistory(previous => next.revision >= previous.revision ? next : previous);
  }, []);

  const run = useCallback(async (action: () => Promise<unknown>, message?: string) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setNotice(null);
    try {
      await action();
      await refresh();
      if (message) setNotice({ text: message, error: false });
    } catch (error) {
      setNotice({ text: String(error), error: true });
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }, [refresh]);

  const close = useCallback(() => {
    if (native) void invoke("close_toolbox").catch(error => setNotice({ text: String(error), error: true }));
    else setPage("menu");
  }, []);

  const goBack = useCallback(() => {
    if (pageRef.current === "menu") close();
    else if (pageRef.current === "colors") setPage("color-menu");
    else if (["held", "recent"].includes(pageRef.current)) setPage("image-menu");
    else setPage("menu");
  }, [close]);

  useEffect(() => {
    document.documentElement.dataset.theme = context.darkMode ? "dark" : "light";
    if (context.anchor) setAnchor(context.anchor);
  }, [context]);

  useEffect(() => {
    setQuery("");
    setNotice(nextPageNotice.current);
    nextPageNotice.current = null;
    setDropActive(false);
    requestAnimationFrame(() => surface.current?.querySelector<HTMLButtonElement>("button[data-autofocus]")?.focus());
  }, [page]);

  useEffect(() => {
    if (!notice || notice.error) return;
    const timer = window.setTimeout(() => setNotice(null), 2200);
    return () => clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(null), 1600);
    return () => clearTimeout(timer);
  }, [copied]);

  useEffect(() => {
    if (!native) return;
    const appWindow = getCurrentWindow();
    const stops: (() => void)[] = [];
    let cancelled = false;
    const retain = (stop: () => void) => cancelled ? stop() : stops.push(stop);
    const error = (value: unknown) => !cancelled && setNotice({ text: String(value), error: true });
    // An image dropped on the pet could not be saved: explain it on the page it was meant for.
    const showDropError = (text: string) => {
      const problem = { text, error: true };
      if (pageRef.current === "held") { setNotice(problem); return; }
      nextPageNotice.current = problem;
      setPage("held");
    };
    void appWindow.listen("toolbox-changed", () => void refresh().catch(error)).then(retain).catch(error);
    void appWindow.listen<Context>("toolbox-open", event => {
      setContext(event.payload);
      if (event.payload.dropError) showDropError(event.payload.dropError);
      else { setPage("menu"); setNotice(null); }
      void refresh().catch(error);
    }).then(retain).catch(error);
    void appWindow.listen("toolbox-drop-saved", () => setNotice({ text: "Saved from your pet.", error: false })).then(retain).catch(error);
    void appWindow.listen<{ side: string; y: number }>("toolbox-anchor", event => setAnchor(event.payload)).then(retain).catch(error);
    void invoke<Context>("toolbox_ready").then(value => {
      if (cancelled) return;
      setContext(value);
      if (value.dropError) showDropError(value.dropError);
    }).catch(error);
    void refresh().catch(error);
    return () => { cancelled = true; stops.forEach(stop => stop()); };
  }, [close, refresh, run]);

  // Listen on the window: clicking in the panel can move focus to the body,
  // where the panel's own key handler no longer hears Escape.
  useEffect(() => {
    const onEscape = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") { event.preventDefault(); goBack(); }
    };
    window.addEventListener("keydown", onEscape);
    return () => window.removeEventListener("keydown", onEscape);
  }, [goBack]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)
        && ["menu", "color-menu", "image-menu"].includes(page)) {
      const buttons = Array.from(surface.current?.querySelectorAll<HTMLButtonElement>(".radial-choice") ?? []);
      const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
      const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1
        : (index + (event.key === "ArrowUp" || event.key === "ArrowLeft" ? -1 : 1) + buttons.length) % buttons.length;
      buttons[next]?.focus(); event.preventDefault();
    }
  };

  const copyText = (entry: TextEntry) => void run(async () => {
    if (native) await invoke("copy_toolbox_text", { text: entry.text });
    else await navigator.clipboard.writeText(entry.text);
    setCopied(entry.id);
  }, "Copied to clipboard.");

  const pickColor = () => void run(async () => {
    let color: string | null = null;
    if (context.platform === "macos") color = await invoke<string | null>("pick_screen_color");
    else {
      const EyeDropper = (window as EyeDropperWindow).EyeDropper;
      if (!EyeDropper) throw new Error("Screen color picking is unavailable on this system. You can still collect copied color codes.");
      try { color = (await new EyeDropper().open()).sRGBHex; }
      catch (error) { if (error instanceof DOMException && error.name === "AbortError") return; throw error; }
    }
    if (color) {
      if (native) await invoke("save_picked_color", { color });
      else setHistory(h => ({ ...h, colors: [{ id: String(Date.now()), text: color!, hex: color!, ink: "#17151c", createdAt: Date.now() }, ...h.colors] }));
      setPage("colors");
    }
  });

  const importFiles = (files: File[]) => void run(async () => {
    if (files.length === 0) throw new Error("Drop an image file here, or copy the image and find it in Recent screenshots.");
    if (files.length + history.heldImages.length > HELD_LIMIT) throw new Error(`There is room for ${HELD_LIMIT} images. Remove an image or choose fewer files.`);
    for (const file of files) {
      if (file.size > 40 * 1024 * 1024) throw new Error(`${file.name} is too large (40 MB maximum).`);
      const data = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result).split(",")[1]);
        reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
        reader.readAsDataURL(file);
      });
      if (!native) throw new Error("Open Baalert to hold files and drag them to other apps.");
      await invoke("hold_image_data", { name: file.name, data });
    }
    setPage("held");
  }, "Images are ready to drag.");

  const receiveDrop = (event: DragEvent) => {
    event.preventDefault();
    event.stopPropagation();
    setDropActive(false);
    const files = Array.from(event.dataTransfer.files);
    if (files.length) { importFiles(files); return; }
    const html = event.dataTransfer.getData("text/html");
    const imageUrl = html ? new DOMParser().parseFromString(html, "text/html").querySelector("img")?.getAttribute("src") : null;
    const uri = event.dataTransfer.getData("text/uri-list").split(/\r?\n/).find(line => line && !line.startsWith("#"));
    const url = imageUrl || uri;
    if (!url) { setNotice({ text: "Drop an image file here, or copy the image and find it in Recent screenshots.", error: true }); return; }
    void run(async () => {
      await invoke("hold_image_url", { url });
      setPage("held");
    }, "Image is ready to drag.");
  };

  const remove = (collection: Page, id: string) => void run(() => invoke("remove_toolbox_item", { collection, id }));
  const chooseImages = () => {
    if (native && context.platform === "macos") void run(() => invoke("choose_held_images"));
    else picker.current?.click();
  };
  const clear = () => void run(() => invoke("clear_toolbox_collection", { collection: page }), "All items cleared.");
  const imageEntries = page === "held" ? history.heldImages : history.recentImages;
  const isMenu = ["menu", "color-menu", "image-menu"].includes(page);
  const count = page === "texts" ? history.texts.length : page === "colors" ? history.colors.length : imageEntries.length;


  return <main ref={surface} className={`pet-tools tools-${anchor.side} ${isMenu ? "tools-menu" : "tools-list"}`}
    style={{ "--connector-y": `${anchor.y}px` } as CSSProperties} onKeyDown={onKeyDown}
    onDragOver={event => { event.preventDefault(); event.dataTransfer.dropEffect = "copy"; setDropActive(true); }}
    onDragLeave={event => { if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget)) setDropActive(false); }}
    onDrop={receiveDrop}>
    <section className="tools-surface" aria-label={pageTitles[page]}>
      <header className="tools-header">
        {page !== "menu" && <button className="tools-icon-button" onClick={goBack} aria-label="Back"><ArrowLeft size={17} /></button>}
        <div className="tools-heading"><span className="tools-eyebrow">BAALERT · YOUR POCKET TOOLS</span><h1>{pageTitles[page]}</h1></div>
        <button className="tools-icon-button tools-close" onClick={close} aria-label="Close tools"><X size={17} /></button>
      </header>

      {isMenu ? <>
        <div className={`radial-menu ${page !== "menu" ? "radial-submenu" : ""}`} aria-label={pageTitles[page]}>
          <div className="radial-orbit" />
          <button className="radial-center" onClick={page === "menu" ? close : goBack} aria-label={page === "menu" ? "Close menu" : "Back to main menu"}>
            {page === "color-menu" ? <Palette size={27} /> : page === "image-menu" ? <Images size={27} /> : <span className="tools-spark">✳</span>}
          </button>
          {page === "menu" ? <>
            <RadialChoice disabled={busy} label="Dashboard" detail="Your home base" icon={LayoutDashboard} color="var(--purple)" position="top" action={() => void run(() => native ? invoke("open_dashboard") : Promise.resolve())} />
            <RadialChoice disabled={busy} label="Pick color" detail={`${history.colors.length} saved`} icon={Pipette} color="var(--pink)" position="right" action={() => setPage("color-menu")} />
            <RadialChoice disabled={busy} label="Clipboard history" detail="Copied text" icon={ClipboardList} color="var(--yellow)" position="bottom" action={() => setPage("texts")} />
            <RadialChoice disabled={busy} label="Image holder" detail={`${history.heldImages.length}/${HELD_LIMIT} held`} icon={Images} color="var(--cyan)" position="left" action={() => setPage("image-menu")} />
          </> : page === "color-menu" ? <>
            <RadialChoice disabled={busy} label="Pick a color" detail="Anywhere on screen" icon={Pipette} color="var(--pink)" position="top" action={pickColor} />
            <RadialChoice disabled={busy} label="View colors" detail={`${history.colors.length} colors picked`} icon={Eye} color="var(--lime)" position="bottom" action={() => setPage("colors")} />
          </> : <>
            <RadialChoice disabled={busy} label="Hold images" detail={`${history.heldImages.length}/${HELD_LIMIT} · drop & reuse`} icon={ImagePlus} color="var(--cyan)" position="top" action={() => setPage("held")} />
            <RadialChoice disabled={busy} label="Recent screenshots" detail={`${history.recentImages.length}/5 recent images`} icon={Camera} color="var(--yellow)" position="bottom" action={() => setPage("recent")} />
          </>}
        </div>
        <p className="tools-menu-hint">A few useful things, always by your side.</p>
      </> : <>
        <div className="tools-toolbar">
          <span>{count}{page === "held" ? `/${HELD_LIMIT} images` : page === "recent" ? "/5 images" : " saved"}</span>
          <div>
            {page === "colors" && <button onClick={pickColor} disabled={busy} data-autofocus><Pipette size={14} /> Pick</button>}
            {page === "recent" && <button onClick={() => void run(() => invoke("take_toolbox_screenshot"))} disabled={busy} data-autofocus><Camera size={14} /> Take screenshot</button>}
            {page === "held" && <button onClick={chooseImages} disabled={busy || count >= HELD_LIMIT} data-autofocus><Plus size={14} /> Add</button>}
            {page === "texts" && <button onClick={() => void run(() => invoke("set_clipboard_monitoring", { enabled: !history.monitoring }))} disabled={busy} data-autofocus>
              {history.monitoring ? <Pause size={14} /> : <Play size={14} />}{history.monitoring ? "Pause" : "Resume"}</button>}
            <button onClick={clear} disabled={busy || count === 0}><Trash2 size={13} /> Clear all</button>
          </div>
        </div>

        {page === "held" && <button type="button" role="switch" aria-checked={history.dropOnPet} className="tools-switch" disabled={busy}
          onClick={() => void run(() => invoke("set_drop_on_pet", { enabled: !history.dropOnPet }))}>
          <span><strong>Drop images on your pet</strong><small>{history.dropOnPet ? "On · drag an image onto your pet to save it here" : "Off · only this panel accepts images"}</small></span>
          <i aria-hidden="true" />
        </button>}

        {page === "texts" && <label className="tools-search"><Search size={14} /><input value={query} onChange={e => setQuery(e.target.value)} placeholder="Find copied text…" aria-label="Search clipboard history" /></label>}

        {page === "colors" && <div className="tools-history tools-color-history">
          {history.colors.length === 0 ? <Empty icon={Palette} title="A palette in your pocket" text="Pick a color from your screen, or copy a color code. It will be waiting here." /> : history.colors.map(entry =>
            <button key={entry.id} className="tools-color-row" style={{ background: `linear-gradient(${entry.hex}, ${entry.hex}), #fff`, color: entry.ink }} onClick={() => copyText(entry)} disabled={busy} title={`Copy ${entry.text}`}>
              <span><strong>{entry.text}</strong><small>{timeLabel(entry.createdAt)}</small></span>
              {copied === entry.id ? <Check size={17} /> : <Copy size={16} />}
            </button>)}
        </div>}

        {page === "texts" && <div className="tools-history tools-text-history">
          {history.texts.length === 0 ? <Empty icon={ClipboardList} title="Copy now. Find it later." text="Copied text lives here. Colors also join your palette; images go to Recent screenshots." />
          : history.texts.filter(entry => entry.text.toLowerCase().includes(query.toLowerCase())).map(entry =>
            <div className="tools-text-row" key={entry.id}>
              <button className="tools-copy-text" onClick={() => copyText(entry)} disabled={busy} title="Copy full text">
                <strong>{entry.text}</strong><small>{timeLabel(entry.createdAt)}{copied === entry.id && " · Copied!"}</small>
              </button>
              <button className="tools-icon-button" aria-label="Remove text" title="Remove text" disabled={busy} onClick={() => remove("texts", entry.id)}><X size={14} /></button>
            </div>)}
          {history.texts.length > 0 && !history.texts.some(entry => entry.text.toLowerCase().includes(query.toLowerCase())) && <p className="tools-no-results">No matching text.</p>}
        </div>}

        {(page === "held" || page === "recent") && <div className="tools-image-list tools-history">
          {imageEntries.length === 0 ? <Empty icon={page === "held" ? ImagePlus : Camera}
            title={page === "held" ? "Drop it. Keep it handy." : "Your latest captures, together."}
            text={page === "held" ? `Drop up to ${HELD_LIMIT} images here. Drag them into other apps as often as you like.` : "Take a screenshot here, or copy any image to your clipboard. Your newest 5 appear automatically."} />
          : imageEntries.map(entry => <article key={entry.id} className="tools-image-row">
            <button className="tools-image-drag" aria-label={`Drag ${entry.name} to another app`} title="Drag to another app · your image stays here" disabled={busy}
              onPointerDown={event => { if (event.button === 0) { event.currentTarget.setPointerCapture(event.pointerId); dragOrigin.current = { id: entry.id, x: event.clientX, y: event.clientY }; } }}
              onPointerUp={() => { dragOrigin.current = null; }}
              onPointerCancel={() => { dragOrigin.current = null; }}
              onPointerMove={event => {
                const start = dragOrigin.current;
                if (!start || start.id !== entry.id || !(event.buttons & 1) || Math.hypot(event.clientX - start.x, event.clientY - start.y) < 5) return;
                dragOrigin.current = null;
                event.currentTarget.releasePointerCapture(event.pointerId);
                void run(() => invoke("drag_toolbox_image", { collection: page, id: entry.id }));
              }}>
              <img src={entry.thumbnail} alt={entry.name} draggable={false} /><span><Grip size={13} /> Drag</span>
            </button>
            <div className="tools-image-detail"><strong title={entry.name}>{entry.name}</strong><small>{entry.width} × {entry.height} · {entry.source === "screenshot" ? "Screenshot" : entry.source === "clipboard" ? "Clipboard" : "Held"}</small><time dateTime={new Date(entry.createdAt).toISOString()}>{timeLabel(entry.createdAt)}</time></div>
            <div className="tools-image-actions"><button className="tools-icon-button" title="Copy image" aria-label={`Copy ${entry.name}`} disabled={busy}
              onClick={() => void run(async () => { await invoke("copy_toolbox_image", { collection: page, id: entry.id }); setCopied(entry.id); }, "Image copied.")}>
              {copied === entry.id ? <Check size={14} /> : <Copy size={14} />}</button>
              <button className="tools-icon-button" title="Remove image" aria-label={`Remove ${entry.name}`} disabled={busy} onClick={() => remove(page, entry.id)}><X size={14} /></button></div>
          </article>)}
          {page === "held" && imageEntries.length > 0 && imageEntries.length < HELD_LIMIT && <button className="tools-drop-more" onClick={chooseImages} disabled={busy}><Plus size={15} /> Drop or add {HELD_LIMIT - imageEntries.length} more</button>}
        </div>}
        <p className="tools-list-hint">{page === "held" ? "Drag to reuse. Your images stay until you remove them."
          : page === "recent" ? "Newest 5 · Drag to reuse, or click the copy button."
          : page === "colors" ? "Click a color to copy · Scroll for more"
          : "Click to copy the full text · 100 most recent entries"}</p>
      </>}

      <footer className="tools-footer"><span className={`tools-status-dot ${!history.monitoring ? "paused" : ""}`} />
        {history.monitoring ? "Saved on this device" : "Clipboard capture paused"}<span className="tools-shortcut">esc to {page === "menu" ? "close" : "go back"}</span></footer>
    </section>
    {dropActive && <div className="tools-drop-overlay"><ImagePlus size={30} /><strong>{history.heldImages.length >= HELD_LIMIT ? "Image holder is full" : "Drop to hold"}</strong><span>{history.heldImages.length}/{HELD_LIMIT} images held</span></div>}
    {(notice || history.captureError) && <div className={`tools-notice ${notice?.error || (!notice && history.captureError) ? "tools-error" : ""}`} role={notice?.error ? "alert" : "status"}>
      <span>{notice?.text ?? history.captureError}</span>{notice && <button aria-label="Dismiss message" onClick={() => setNotice(null)}><X size={13} /></button>}
    </div>}
    <input ref={picker} type="file" hidden multiple accept="image/png,image/jpeg,image/gif,image/webp,image/bmp,image/tiff" onChange={event => { importFiles(Array.from(event.target.files ?? [])); event.target.value = ""; }} />
  </main>;
}

function Empty({ icon: Icon, title, text }: { icon: LucideIcon; title: string; text: string }) {
  return <div className="tools-empty"><div><Icon size={29} /></div><h2>{title}</h2><p>{text}</p></div>;
}

function RadialChoice({ label, detail, icon: Icon, color, position, action, disabled }: {
    label: string; detail: string; icon: LucideIcon; color: string; position: string; action: () => void; disabled: boolean;
  }) {
    return <button className={`radial-choice radial-${position}`} style={{ "--choice-color": color } as CSSProperties}
      onClick={action} disabled={disabled} data-autofocus={position === "top" ? true : undefined}>
      <Icon size={23} strokeWidth={2.2} /><strong>{label}</strong><span>{detail}</span>
    </button>;
  }
