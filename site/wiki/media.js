const viewer = document.createElement("dialog");
viewer.className = "viewer";
viewer.setAttribute("aria-label", "Screenshot viewer");
const closeViewer = document.createElement("button");
closeViewer.textContent = "Close ×";
closeViewer.autofocus = true;
closeViewer.addEventListener("click", () => viewer.close());
viewer.append(closeViewer);
document.body.append(viewer);
viewer.addEventListener("click", event => {
  if (event.target === viewer) viewer.close();
});
viewer.addEventListener("close", () => viewer.querySelector("figure")?.remove());

function controls(figure, enlarged) {
  const image = figure.querySelector("img");
  const poster = image.src;
  const actions = document.createElement("div");
  actions.className = "demo-actions";
  if (figure.dataset.motion) {
    const play = document.createElement("button");
    play.textContent = "▶ Play demo";
    play.addEventListener("click", () => {
      const playing = image.src !== poster;
      image.src = playing ? poster : figure.dataset.motion;
      play.textContent = playing ? "▶ Play demo" : "■ Stop demo";
    });
    actions.append(play);
  }
  const link = figure.querySelector("a");
  if (!enlarged) {
    const zoom = document.createElement("button");
    zoom.textContent = "Enlarge ↗";
    function openViewer() {
      const copy = figure.cloneNode(true);
      copy.querySelector(".demo-actions").remove();
      copy.querySelector("img").src = poster;
      copy.querySelector("img").loading = "eager";
      controls(copy, true);
      viewer.append(copy);
      viewer.showModal();
      if (image.src !== poster) {
        actions.querySelector("button").click();
        copy.querySelector("button").click();
      }
    }
    link.addEventListener("click", event => {
      if (event.ctrlKey || event.metaKey || event.shiftKey) return;
      event.preventDefault();
      openViewer();
    });
    zoom.addEventListener("click", openViewer);
    actions.append(zoom);
  } else {
    const original = document.createElement("a");
    original.textContent = "Open original ↗";
    original.href = poster;
    original.target = "_blank";
    original.rel = "noopener";
    actions.append(original);
    link.replaceWith(image);
  }
  figure.append(actions);
}

document.querySelectorAll("figure.demo").forEach(figure => controls(figure, false));
