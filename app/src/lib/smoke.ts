import { invoke } from "@tauri-apps/api/core";

/**
 * CI starts the app with `--smoke-test` and one published review. Once a hunk is on screen the
 * app is told so and exits. Without the flag this costs one command call.
 */
export async function watchForSmokeTest(
  isDrawn: () => boolean = () => document.querySelector(".hunk") !== null,
  every = 250,
): Promise<void> {
  if (!(await invoke<boolean>("smoke_mode"))) return;
  const timer = setInterval(() => {
    if (!isDrawn()) return;
    clearInterval(timer);
    void invoke("smoke_pass");
  }, every);
}
