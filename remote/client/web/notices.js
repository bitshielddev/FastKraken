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
  const offer = document.getElementById("offer");
  const [offerText, offerLink] = offer.children;
  const copyButton = document.getElementById("copy");
  const dismissButton = document.getElementById("dismiss");
  let unsaved = "";
  let hinting = 0;

  function hideOffer() {
    offer.hidden = true;
    unsaved = "";
    offerLink.removeAttribute("href");
  }

  copyButton.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(unsaved);
      hideOffer();
    } catch (error) {
      console.error(error);
      offerText.textContent = "The browser did not allow the copy.";
    }
  });
  dismissButton.addEventListener("click", hideOffer);
  offerLink.addEventListener("click", () => setTimeout(hideOffer));

  function endHint() {
    clearTimeout(hinting);
    hinting = 0;
  }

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
        hideOffer();
      } catch {
        unsaved = text;
        offerText.textContent = "The app copied some text.";
        offerLink.hidden = true;
        copyButton.hidden = false;
        offer.hidden = false;
      }
    },
    open(text) {
      const url = link(text);
      if (!url) return;
      if (navigator.userActivation?.isActive) {
        window.open(url, "_blank", "noopener,noreferrer");
        return;
      }
      offerText.textContent = "Open";
      offerLink.href = url;
      offerLink.textContent = url;
      offerLink.hidden = false;
      copyButton.hidden = true;
      offer.hidden = false;
    },
  };
}
