// The clock and date. It wakes once a minute, on the minute, and at once when the page
// is shown again (timers sleep in hidden pages); the time is the computer's.

import { createSignal, onCleanup } from "solid-js";

export function Clock() {
  const [now, setNow] = createSignal(new Date());
  let timer = 0;
  const tick = () => {
    setNow(new Date());
    clearTimeout(timer);
    timer = window.setTimeout(tick, 60_000 - (Date.now() % 60_000) + 20);
  };
  tick();
  const shown = () => {
    if (!document.hidden) tick();
  };
  document.addEventListener("visibilitychange", shown);
  onCleanup(() => {
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", shown);
  });
  return (
    <div class="clock">
      <time class="clock-time">{now().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</time>
      <span class="clock-date">{now().toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" })}</span>
    </div>
  );
}
