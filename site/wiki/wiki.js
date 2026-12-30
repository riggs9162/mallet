const searchBox = document.querySelector(".mast search");
const input = searchBox.querySelector("input");
const results = searchBox.querySelector(".results");
const root = searchBox.dataset.root;
let index;

function search() {
  const query = input.value.toLowerCase().trim();
  results.hidden = !query;
  results.replaceChildren();
  if (!query || !index) return;
  const words = query.split(/\s+/);
  const hits = [];
  for (const [url, title, text] of index) {
    const heading = title.toLowerCase();
    const content = text.toLowerCase();
    if (!words.every(word => heading.includes(word) || content.includes(word))) continue;
    const topic = heading.split(" / ").at(-1);
    const rank = topic === query ? 0 : topic.startsWith(query) ? 1 : heading.includes(query) ? 2 : 3;
    hits.push({ url, title, text, rank });
  }
  hits.sort((a, b) => a.rank - b.rank);
  for (const hit of hits.slice(0, 18)) {
    const link = document.createElement("a");
    link.href = root + hit.url;
    link.textContent = hit.title;
    const excerpt = document.createElement("small");
    const start = Math.max(0, hit.text.toLowerCase().indexOf(words[0]) - 42);
    excerpt.textContent = (start ? "…" : "") + hit.text.slice(start, start + 148) +
      (hit.text.length > start + 148 ? "…" : "");
    link.append(excerpt);
    results.append(link);
  }
  if (!hits.length) {
    const message = document.createElement("p");
    message.textContent = "No matches. Try a tool name or shortcut.";
    results.append(message);
  }
  results.scrollTop = 0;
}

async function loadIndex() {
  if (index) {
    search();
    return;
  }
  try {
    const response = await fetch(root + "search.json");
    if (!response.ok) throw new Error();
    index = await response.json();
    if (document.activeElement === input) search();
  } catch {
    input.placeholder = "Search unavailable. Browse the chapter links below.";
    results.hidden = true;
  }
}

searchBox.hidden = false;
input.addEventListener("focus", loadIndex);
input.addEventListener("input", search);
searchBox.addEventListener("keydown", event => {
  const current = document.activeElement;
  if (event.key === "Escape") {
    input.focus();
    results.hidden = true;
  } else if (event.key === "Enter" && current === input && !results.hidden) {
    results.querySelector("a")?.click();
  } else if (event.key === "ArrowDown" && !results.hidden) {
    event.preventDefault();
    (current === input ? results.querySelector("a") : current.nextElementSibling)?.focus();
  } else if (event.key === "ArrowUp" && current !== input) {
    event.preventDefault();
    (current.previousElementSibling || input).focus();
  }
});
document.addEventListener("keydown", event => {
  if (event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey || event.target.matches("input,textarea")) return;
  event.preventDefault();
  input.focus();
  input.scrollIntoView({ block: "start" });
});
document.addEventListener("click", event => {
  if (event.target !== input) results.hidden = true;
});
searchBox.addEventListener("focusout", event => {
  if (!searchBox.contains(event.relatedTarget)) results.hidden = true;
});

const links = [...document.querySelectorAll(".contents a")];
if (links.length > 20) {
  const filter = document.createElement("input");
  filter.type = "search";
  filter.placeholder = "Filter tool names";
  filter.setAttribute("aria-label", filter.placeholder);
  document.querySelector(".contents ul").before(filter);
  filter.addEventListener("input", () => {
    for (const link of links) link.parentElement.hidden = !link.textContent.includes(filter.value.trim().toLowerCase());
  });
}

if (links.length) {
  const sections = links.map(link => document.getElementById(link.hash.slice(1)));
  function markChapter() {
    const active = Math.max(0, sections.findLastIndex(section => section.getBoundingClientRect().top <= 114));
    links.forEach((link, i) => {
      if (i === active) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    });
  }
  markChapter();
  window.addEventListener("scroll", markChapter, { passive: true });
}
