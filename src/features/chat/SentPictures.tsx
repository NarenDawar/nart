import { useEffect, useRef, useState, type MouseEvent } from "react";
import { commands, type AttachmentRef, type PictureSize } from "../../ipc/bindings";
import { Icon } from "../../icons";

type SentPicture = AttachmentRef & { picture: PictureSize };

const thumbCache = new Map<number, string>();

function thumbSize(picture: PictureSize): { width: number; height: number } {
  const w = Math.max(1, picture.width);
  const h = Math.max(1, picture.height);
  const scale = Math.min(160 / w, 120 / h, 1);
  return { width: Math.max(1, Math.round(w * scale)), height: Math.max(1, Math.round(h * scale)) };
}

function Thumb({ picture }: { picture: SentPicture }) {
  const [src, setSrc] = useState<string | null>(() => thumbCache.get(picture.id) ?? null);
  useEffect(() => {
    if (thumbCache.has(picture.id)) return;
    let live = true;
    commands.attachmentPicture(picture.id, true).then(
      (url) => {
        thumbCache.set(picture.id, url);
        if (live) setSrc(url);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [picture.id]);
  const size = thumbSize(picture.picture);
  return (
    <img
      src={src ?? undefined}
      alt=""
      width={size.width}
      height={size.height}
      style={{ width: `${String(size.width)}px`, height: `${String(size.height)}px` }}
    />
  );
}

/** Sent pictures as thumbnails that open larger in a native dialog. */
export function SentPictures({ pictures }: { pictures: SentPicture[] }) {
  const [selected, setSelected] = useState<SentPicture | null>(null);
  const [fullSrc, setFullSrc] = useState<string | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    const d = dialog.current;
    if (!d || selected === null) return;
    if (typeof d.showModal === "function") {
      if (!d.open) d.showModal();
    } else {
      d.setAttribute("open", "");
    }
  }, [selected]);

  useEffect(() => {
    if (selected === null) return;
    let live = true;
    commands.attachmentPicture(selected.id, false).then(
      (url) => {
        if (live) setFullSrc(url);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [selected]);

  const close = () => {
    const d = dialog.current;
    if (d) {
      if (typeof d.close === "function") d.close();
      else d.removeAttribute("open");
    }
    setSelected(null);
    setFullSrc(null);
  };

  const onBackdrop = (e: MouseEvent<HTMLDialogElement>) => {
    if (e.target === dialog.current) close();
  };

  return (
    <>
      <ul className="sentpics" aria-label="Attached pictures">
        {pictures.map((p) => (
          <li key={p.id}>
            <button
              type="button"
              className="sentpic"
              aria-label={`Open ${p.filename}`}
              onClick={() => {
                setFullSrc(null);
                setSelected(p);
              }}
            >
              <Thumb picture={p} />
            </button>
          </li>
        ))}
      </ul>
      <dialog
        ref={dialog}
        className="picview"
        aria-label={selected?.filename}
        onClose={() => {
          setSelected(null);
          setFullSrc(null);
        }}
        onClick={onBackdrop}
      >
        {selected !== null && (
          <figure className="picview__figure">
            {fullSrc !== null && (
              <img className="picview__img" src={fullSrc} alt={selected.filename} />
            )}
            <figcaption className="picview__bar">
              <span className="picview__name">{selected.filename}</span>
              <button
                type="button"
                className="icon-button icon-button--small"
                aria-label="Close"
                title="Close"
                onClick={close}
              >
                <Icon.X size={14} />
              </button>
            </figcaption>
          </figure>
        )}
      </dialog>
    </>
  );
}
