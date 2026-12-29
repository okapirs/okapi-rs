const root = document.documentElement;
const system = matchMedia("(prefers-color-scheme: dark)");

// The theme button names the theme it switches to.
const themeButton = document.querySelector(".theme");
const isDark = () => (root.dataset.theme ? root.dataset.theme === "dark" : system.matches);
const nameTheme = () => (themeButton.textContent = isDark() ? "Light theme" : "Dark theme");
themeButton.addEventListener("click", () => {
  root.dataset.theme = isDark() ? "light" : "dark";
  try {
    localStorage.setItem("theme", root.dataset.theme);
  } catch {}
  nameTheme();
});
system.addEventListener("change", nameTheme);
nameTheme();
themeButton.hidden = false;

// Lets the bars of the chart grow for as long as the measured jobs took.
const replayButton = document.querySelector(".replay");
const label = replayButton.textContent;
const bars = [...document.querySelectorAll(".bar")].map((element) => {
  const output = element.querySelector("output");
  return { element, output, seconds: Number(element.dataset.seconds), result: output.textContent };
});
let frame = 0;

function draw(elapsed) {
  for (const { element, output, seconds, result } of bars) {
    const done = elapsed >= seconds;
    element.style.setProperty("--progress", done ? 1 : elapsed / seconds);
    const text = done ? result : `${elapsed.toFixed(1)} s`;
    if (output.textContent !== text) output.textContent = text;
  }
}

function stop() {
  cancelAnimationFrame(frame);
  frame = 0;
  draw(Infinity);
  replayButton.textContent = label;
}

replayButton.addEventListener("click", () => {
  if (frame) return stop();
  replayButton.textContent = "Show the results";
  const start = performance.now();
  const longest = Math.max(...bars.map((bar) => bar.seconds));
  const step = (now) => {
    const elapsed = Math.max(0, now - start) / 1000;
    if (elapsed >= longest) return stop();
    draw(elapsed);
    frame = requestAnimationFrame(step);
  };
  frame = requestAnimationFrame(step);
});
replayButton.hidden = false;

for (const block of document.querySelectorAll("section pre:not(.output)")) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "copy";
  button.textContent = "Copy";
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(block.textContent);
      button.textContent = "Copied";
    } catch {
      getSelection().selectAllChildren(block);
      button.textContent = "Selected";
    }
    setTimeout(() => (button.textContent = "Copy"), 2000);
  });
  const wrapper = document.createElement("div");
  wrapper.className = "code";
  block.replaceWith(wrapper);
  wrapper.append(block, button);
}
