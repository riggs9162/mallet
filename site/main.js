/**
 * Mallet's website: the grid coordinate readout, the showcase clips, the lighting comparison, download links
 * for the latest release, download counts across every release, the Discord server card and
 * roadmap progress read from docs/ROADMAP.md.
 */

const REPO = "riggs9162/mallet";
const RELEASES_URL = `https://api.github.com/repos/${REPO}/releases`;

/** Releases asked for per request, the most GitHub returns at once. */
const RELEASES_PER_PAGE = 100;

/** Pages of releases read at most, so a broken response cannot loop forever. */
const MAX_RELEASE_PAGES = 10;

/** File name endings of the programs people download, leaving out checksums and source archives. */
const PROGRAM_ASSETS = { windows: "windows-x64.exe", linux: "linux-x64.tar.gz" };
const ROADMAP_URL = `https://raw.githubusercontent.com/${REPO}/main/docs/ROADMAP.md`;
const ROADMAP_PAGE = `https://github.com/${REPO}/blob/main/docs/ROADMAP.md`;

/** Most Discord members the community card lists before summing up the rest. */
const DISCORD_MEMBERS_SHOWN = 6;

/** World units per grid cell in the hero, matching Mallet's default grid of 16. */
const UNITS_PER_CELL = 16;

/**
 * Shows the pointer's position over the hero in snapped map units, like Hammer's status bar.
 * @param {HTMLElement} area
 */
function setUpCoordinates(area) {
  const readout = area.querySelector("[data-coord-readout]");
  if (!readout) {
    return;
  }
  const cell = parseFloat(getComputedStyle(area).getPropertyValue("--cell")) || 40;
  area.addEventListener("pointermove", (event) => {
    const box = area.getBoundingClientRect();
    const x = Math.round((event.clientX - box.left - box.width / 2) / cell) * UNITS_PER_CELL;
    const y = Math.round((box.top + box.height / 2 - event.clientY) / cell) * UNITS_PER_CELL;
    readout.textContent = `x ${x}  y ${y}`;
  });
}

/**
 * Lets the range input over the lighting picture move the split between the two views.
 * @param {HTMLElement} figure
 */
function setUpComparison(figure) {
  const range = figure.querySelector("input[type=range]");
  const update = () => figure.style.setProperty("--split", `${range.value}%`);
  range.addEventListener("input", update);
  update();
}

/**
 * Plays each showcase clip only while it is on screen. Visitors who ask for less motion get
 * the still picture with the browser's own controls instead.
 * @param {NodeListOf<HTMLVideoElement>} clips
 */
function setUpClips(clips) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
    clips.forEach((clip) => { clip.controls = true; });
    return;
  }
  const observer = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      if (isIntersecting) {
        target.play().catch(() => { target.controls = true; });
      } else {
        target.pause();
      }
    }
  }, { threshold: 0.25 });
  clips.forEach((clip) => observer.observe(clip));
}

/**
 * Whether the visitor seems to be on Linux, so its download is offered first.
 * @returns {boolean}
 */
function onLinux() {
  const platform = navigator.userAgentData?.platform || navigator.platform || navigator.userAgent;
  return /linux/i.test(platform) && !/android/i.test(navigator.userAgent);
}

/**
 * A byte count as megabytes for the download buttons.
 * @param {number} bytes
 * @returns {string}
 */
function megabytes(bytes) {
  return `${(bytes / 1048576).toFixed(1)} MB`;
}

/**
 * A count written out with the visitor's digit grouping.
 * @param {number} count
 * @returns {string}
 */
function formatCount(count) {
  return count.toLocaleString();
}

/**
 * Every published release, newest first, or null when GitHub cannot be reached.
 * @returns {Promise<object[] | null>}
 */
async function fetchReleases() {
  const releases = [];
  for (let page = 1; page <= MAX_RELEASE_PAGES; page++) {
    let batch;
    try {
      const response = await fetch(`${RELEASES_URL}?per_page=${RELEASES_PER_PAGE}&page=${page}`, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!response.ok) {
        return releases.length ? releases : null;
      }
      batch = await response.json();
    } catch {
      return releases.length ? releases : null;
    }
    releases.push(...batch.filter((release) => !release.draft));
    if (batch.length < RELEASES_PER_PAGE) {
      break;
    }
  }
  return releases;
}

/**
 * How many times the given asset was downloaded, or 0 when the release does not have it.
 * @param {object[]} assets
 * @param {string} name
 * @returns {number}
 */
function downloadsOf(assets, name) {
  return assets.find((asset) => asset.name === name)?.download_count ?? 0;
}

/**
 * How many times people downloaded the Windows and Linux programs across all releases.
 * Bots fetch every file of a release once, checksums included, and almost nobody downloads a
 * checksum on its own, so each program's checksum downloads are taken off its count.
 * GitHub's own source code archives are never counted.
 * @param {object[]} releases
 * @returns {{windows: number, linux: number, total: number}}
 */
function countDownloads(releases) {
  const counts = { windows: 0, linux: 0, total: 0 };
  for (const release of releases) {
    const assets = release.assets || [];
    for (const [os, ending] of Object.entries(PROGRAM_ASSETS)) {
      for (const asset of assets.filter((candidate) => candidate.name.endsWith(ending))) {
        const people = Math.max(0, asset.download_count - downloadsOf(assets, `${asset.name}.sha256`));
        counts[os] += people;
        counts.total += people;
      }
    }
  }
  return counts;
}

/**
 * Writes the download counts into the download cards, the hero and the download section.
 * @param {{windows: number, linux: number, total: number}} counts
 * @param {number} releaseCount
 */
function showDownloadCounts(counts, releaseCount) {
  for (const os of Object.keys(PROGRAM_ASSETS)) {
    const label = document.querySelector(`[data-download-count="${os}"]`);
    if (label) {
      label.textContent = `Downloaded ${formatCount(counts[os])} times`;
      label.hidden = false;
    }
  }
  for (const total of document.querySelectorAll("[data-download-total]")) {
    total.textContent = `Downloaded ${formatCount(counts.total)} times across ${formatCount(releaseCount)} releases.`;
    total.hidden = false;
  }
}

/**
 * Points the download buttons at the latest release's files, says which version it is and
 * shows how often Mallet was downloaded over all releases.
 * The buttons already lead to the releases page, so a failed request changes nothing.
 */
async function loadRelease() {
  const linux = onLinux();
  const recommended = document.querySelector(`.download[data-os="${linux ? "linux" : "windows"}"]`);
  recommended?.classList.add("recommended");
  const primary = document.querySelector("[data-primary-download]");
  if (primary) {
    primary.textContent = linux ? "Download for Linux" : "Download for Windows";
  }

  const releases = await fetchReleases();
  if (!releases) {
    return;
  }
  showDownloadCounts(countDownloads(releases), releases.length);

  const release = releases.find((candidate) => !candidate.prerelease);
  if (!release) {
    return;
  }

  const assets = release.assets || [];
  for (const link of document.querySelectorAll("[data-asset]")) {
    const asset = assets.find((candidate) => candidate.name.endsWith(link.dataset.asset));
    if (!asset) {
      continue;
    }
    link.href = asset.browser_download_url;
    if (link.classList.contains("button")) {
      link.textContent = `${link.textContent.trim()} (${megabytes(asset.size)})`;
    }
  }

  const main = assets.find((asset) => asset.name.endsWith(PROGRAM_ASSETS[linux ? "linux" : "windows"]));
  if (primary && main) {
    primary.href = main.browser_download_url;
  }

  const version = release.tag_name;
  const date = new Date(release.published_at).toLocaleDateString(undefined, { year: "numeric", month: "long", day: "numeric" });
  const line = document.querySelector("[data-release-line]");
  if (line) {
    line.textContent = `Version ${version.replace(/^v/, "")}, released ${date}. Free, for Windows and Linux.`;
  }
  const summary = document.querySelector("[data-release-summary]");
  if (summary) {
    summary.innerHTML = "";
    summary.append(`The latest release is ${version}, from ${date}. `);
    const notes = document.createElement("a");
    notes.href = release.html_url;
    notes.textContent = "Read what changed";
    summary.append(notes, ".");
  }
}

/**
 * The roadmap's milestones with their ticked and open items.
 * @param {string} markdown
 * @returns {{number: string, title: string, done: number, total: number}[]}
 */
function parseRoadmap(markdown) {
  const milestones = [];
  let current = null;
  for (const line of markdown.split(/\r?\n/)) {
    const heading = line.match(/^## Milestone (\d+): (.+)$/);
    if (heading) {
      current = { number: heading[1], title: heading[2].trim(), done: 0, total: 0 };
      milestones.push(current);
      continue;
    }
    if (line.startsWith("## ")) {
      current = null;
      continue;
    }
    const item = current && line.match(/^\s*- \[( |x|X)\]/);
    if (item) {
      current.total += 1;
      current.done += item[1] === " " ? 0 : 1;
    }
  }
  return milestones.filter((milestone) => milestone.total > 0);
}

/**
 * Fills the roadmap list with each milestone's progress.
 * @param {HTMLOListElement} list
 */
async function loadRoadmap(list) {
  let milestones;
  try {
    const response = await fetch(ROADMAP_URL);
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}`);
    }
    milestones = parseRoadmap(await response.text());
  } catch {
    milestones = [];
  }

  list.innerHTML = "";
  if (milestones.length === 0) {
    const item = document.createElement("li");
    item.className = "milestone";
    const link = document.createElement("a");
    link.href = ROADMAP_PAGE;
    link.textContent = "Read the roadmap on GitHub";
    item.append(link);
    list.append(item);
    return;
  }

  for (const milestone of milestones) {
    const share = Math.round((milestone.done / milestone.total) * 100);
    const item = document.createElement("li");
    item.className = "milestone selectable";

    const name = document.createElement("span");
    name.className = "milestone-name";
    const number = document.createElement("small");
    number.textContent = `Milestone ${milestone.number}`;
    name.append(number, milestone.title.charAt(0).toUpperCase() + milestone.title.slice(1));

    const count = document.createElement("span");
    count.className = "milestone-count";
    count.textContent = `${milestone.done} of ${milestone.total} done`;

    const bar = document.createElement("span");
    bar.className = "milestone-bar";
    bar.setAttribute("role", "progressbar");
    bar.setAttribute("aria-valuenow", String(share));
    bar.setAttribute("aria-valuemin", "0");
    bar.setAttribute("aria-valuemax", "100");
    bar.setAttribute("aria-label", `Milestone ${milestone.number} progress`);
    const fill = document.createElement("span");
    fill.style.width = `${share}%`;
    bar.append(fill);

    item.append(name, count, bar);
    list.append(item);
  }
}

/**
 * An element with a class and, optionally, its text.
 * @param {string} tag
 * @param {string} className
 * @param {string} [text]
 * @returns {HTMLElement}
 */
function element(tag, className, text) {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) {
    node.textContent = text;
  }
  return node;
}

/**
 * Whether a link from Discord's widget data is https and on one of the given hosts, so
 * nothing else ends up in the page.
 * @param {unknown} url
 * @param {string[]} hosts
 * @returns {boolean}
 */
function isSafeUrl(url, hosts) {
  if (typeof url !== "string") {
    return false;
  }
  try {
    const parsed = new URL(url);
    return parsed.protocol === "https:" && hosts.includes(parsed.hostname);
  } catch {
    return false;
  }
}

/**
 * One online member of the Discord server, with their avatar and status.
 * @param {{username: string, status: string, avatar_url: string}} member
 * @returns {HTMLElement}
 */
function discordMember(member) {
  const item = element("li", "discord-member");
  const avatar = element("span", "discord-avatar");
  avatar.dataset.status = String(member.status);
  if (isSafeUrl(member.avatar_url, ["cdn.discordapp.com"])) {
    const image = document.createElement("img");
    image.src = member.avatar_url;
    image.alt = "";
    image.width = 28;
    image.height = 28;
    image.loading = "lazy";
    image.referrerPolicy = "no-referrer";
    avatar.append(image);
  }
  item.append(avatar, element("span", "discord-member-name", String(member.username)));
  return item;
}

/**
 * The community card: the server's name, who is online and a join button, drawn in the
 * site's own style.
 * @param {{name: string, instant_invite: string, presence_count: number, members: object[]}} widget
 * @returns {HTMLElement}
 */
function discordCard(widget) {
  const card = element("div", "discord-card selectable");
  const title = element("div", "discord-title");
  const online = Number(widget.presence_count) || 0;
  title.append(element("span", "", "discord"), element("span", "discord-online", `${formatCount(online)} online`));

  const body = element("div", "discord-body");
  body.append(element("h3", "discord-name", widget.name));

  const members = Array.isArray(widget.members) ? widget.members : [];
  if (members.length) {
    const list = element("ul", "discord-members");
    list.append(...members.slice(0, DISCORD_MEMBERS_SHOWN).map(discordMember));
    body.append(list);
    const rest = members.length - DISCORD_MEMBERS_SHOWN;
    if (rest > 0) {
      body.append(element("p", "discord-more", `and ${formatCount(rest)} more`));
    }
  }

  const join = element("a", "button", "Join the server");
  join.href = widget.instant_invite;
  join.target = "_blank";
  join.rel = "noopener";
  body.append(join);

  card.append(title, body);
  return card;
}

/**
 * Swaps Discord's own widget for the community card. Discord's widget stays when its data
 * cannot be read or the server has no invite link.
 * @param {HTMLElement} container
 */
async function loadDiscord(container) {
  let widget;
  try {
    const response = await fetch(`https://discord.com/api/guilds/${container.dataset.discord}/widget.json`);
    if (!response.ok) {
      return;
    }
    widget = await response.json();
  } catch {
    return;
  }
  if (typeof widget?.name !== "string" || !isSafeUrl(widget.instant_invite, ["discord.com", "discord.gg"])) {
    return;
  }
  container.replaceChildren(discordCard(widget));
}

document.querySelectorAll("[data-coords]").forEach(setUpCoordinates);
document.querySelectorAll("[data-compare]").forEach(setUpComparison);
setUpClips(document.querySelectorAll("[data-clip]"));
loadRelease();
document.querySelectorAll("[data-roadmap]").forEach(loadRoadmap);
document.querySelectorAll("[data-discord]").forEach(loadDiscord);
