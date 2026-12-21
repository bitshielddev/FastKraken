const LINK_SCHEMES = ["http:", "https:"];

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

  return {
    show(text, label, action) {
      noteText.textContent = text;
      noteButton.hidden = !label;
      noteButton.textContent = label ?? "";
      noteButton.onclick = action ?? null;
      note.hidden = false;
    },
    clear() {
      note.hidden = true;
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
