const search = document.querySelector("aside input");
const empty = document.querySelector("aside [role=status]");
const chapters = Array.from(document.querySelectorAll("aside a"), link => {
  const section = document.querySelector(link.hash);
  return { link, section, text: section.textContent.toLowerCase() };
});

search.hidden = false;
search.addEventListener("input", () => {
  const words = search.value.toLowerCase().trim().split(/\s+/);
  for (const { link, text } of chapters) {
    link.parentElement.hidden = !words.every(word => text.includes(word));
  }
  empty.hidden = chapters.some(({ link }) => !link.parentElement.hidden);
});

search.addEventListener("keydown", event => {
  if (event.key === "Enter") {
    const first = chapters.find(({ link }) => !link.parentElement.hidden);
    first?.link.click();
  }
});

function showCurrentChapter() {
  let current = chapters[0];
  for (const chapter of chapters) {
    if (chapter.section.getBoundingClientRect().top <= 114) current = chapter;
  }
  for (const chapter of chapters) {
    if (chapter === current) chapter.link.setAttribute("aria-current", "location");
    else chapter.link.removeAttribute("aria-current");
  }
}

showCurrentChapter();
window.addEventListener("scroll", showCurrentChapter, { passive: true });

for (const code of document.querySelectorAll("pre code")) {
  const bar = document.createElement("div");
  bar.className = "snippet";
  bar.textContent = code.className.replace("language-", "");
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "Copy";
  button.setAttribute("aria-live", "polite");
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(code.textContent.trimEnd());
      button.textContent = "Copied";
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      button.textContent = "Selected · copy manually";
    }
    setTimeout(() => { button.textContent = "Copy"; }, 2000);
  });
  bar.append(button);
  code.parentElement.before(bar);
}
