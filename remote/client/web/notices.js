const LINK_SCHEMES = ["http:", "https:"];
const HINT_TIME = 3000;

function link(text) {
  try {
    const url = new URL(text);
    return LINK_SCHEMES.includes(url.protocol) ? url.href : null;
  } catch {
    return null;
  }
}

export function createNotices() {
  const note = document.getElementById("note");
  const [noteText, noteButton] = note.children;
  const linkOffer = document.getElementById("link");
  const [, anchor, dismissLink] = linkOffer.children;
  const copyOffer = document.getElementById("copied");
  const [copyText, copyButton, dismissCopy] = copyOffer.children;
  let unsaved = "";
  let hinting = 0;

  function hideLink() {
    linkOffer.hidden = true;
    anchor.removeAttribute("href");
  }

  function hideCopy() {
    copyOffer.hidden = true;
    unsaved = "";
  }

  for (const element of [note, linkOffer, copyOffer]) {
    for (const type of ["pointerdown", "mousedown"]) {
      element.addEventListener(type, (event) => event.preventDefault());
    }
  }
  copyButton.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(unsaved);
      hideCopy();
    } catch (error) {
      console.error(error);
      copyText.textContent = "The browser did not allow the copy.";
    }
  });
  dismissCopy.addEventListener("click", hideCopy);
  dismissLink.addEventListener("click", hideLink);
  anchor.addEventListener("click", () => setTimeout(hideLink));

  function endHint() {
    clearTimeout(hinting);
    hinting = 0;
  }

  function follow() {
    const { offsetTop, height } = window.visualViewport;
    document.body.style.setProperty("--above", `${offsetTop}px`);
    document.body.style.setProperty("--below", `${Math.max(0, window.innerHeight - offsetTop - height)}px`);
  }

  for (const type of ["resize", "scroll"]) window.visualViewport?.addEventListener(type, follow);

  return {
    show(text, label, action) {
      endHint();
      noteText.textContent = text;
      noteButton.hidden = !label;
      noteButton.textContent = label ?? "";
      noteButton.onclick = action ?? null;
      note.hidden = false;
    },
    clear() {
      if (!hinting) note.hidden = true;
    },
    hint(text) {
      if (!note.hidden && !hinting) return;
      this.show(text);
      hinting = setTimeout(() => {
        hinting = 0;
        note.hidden = true;
      }, HINT_TIME);
    },
    async copy(text) {
      try {
        await navigator.clipboard.writeText(text);
        hideCopy();
      } catch {
        unsaved = text;
        copyText.textContent = "The app copied some text.";
        copyOffer.hidden = false;
      }
    },
    open(text) {
      const url = link(text);
      if (!url) return;
      if (navigator.userActivation?.isActive) {
        window.open(url, "_blank", "noopener,noreferrer");
        return;
      }
      anchor.href = url;
      anchor.textContent = url;
      linkOffer.hidden = false;
    },
  };
}
