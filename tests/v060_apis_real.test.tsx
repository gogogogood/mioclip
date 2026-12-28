import { expect, open, test } from "nsh/test";

test("v0.6.0 timers, OS notifications, clipboard image, base64 fs, and disk upload on real windows host", async () => {
  const app = await open("..", {
    width: 520,
    height: 640,
    colorScheme: "light",
    storage: {
      __mioclip_test_scene: "ui_v060_apis",
    },
  });

  // 1. Host-managed per-view timer ticks automatically.
  await app.waitFor("id:card-btn-btn_stop_timer");
  await app.waitFor("text:/Timer ticks: [2-9]\\d*/", { timeout: 2500 });

  // 2. Pushing a subview pauses parent timer; popping resumes it.
  const ticksBeforePushText = app.texts().find((t) => t.startsWith("Timer ticks: "));
  expect(ticksBeforePushText).toBeDefined();
  const ticksBeforePush = parseInt(ticksBeforePushText!.match(/Timer ticks: (\d+)/)?.[1] ?? "0", 10);

  await app.press("id:card-btn-btn_push_sub");
  await app.waitFor("SubView Active - Parent Timer Paused");
  await app.wait(650);
  await app.press("id:ext-custom-settings-back");
  await app.waitFor("id:card-btn-btn_stop_timer");

  const ticksAfterPopText = app.texts().find((t) => t.startsWith("Timer ticks: "));
  expect(ticksAfterPopText).toBeDefined();
  const ticksAfterPop = parseInt(ticksAfterPopText!.match(/Timer ticks: (\d+)/)?.[1] ?? "0", 10);
  expect(ticksAfterPop).toBeLessThanOrEqual(ticksBeforePush + 1);

  const nextPattern = Array.from({ length: 10 }, (_, i) => ticksAfterPop + 1 + i).join("|");
  await app.waitFor(`text:/Timer ticks: (${nextPattern})\\b/`, {
    timeout: 2500,
  });

  // 3. Clearing timers via setMeta({ timers: null }) stops further ticks.
  await app.press("id:card-btn-btn_stop_timer");
  await app.wait(150);
  const frozenText = app.texts().find((t) => t.startsWith("Timer ticks: "));
  expect(frozenText).toBeDefined();
  await app.wait(650);
  const afterWaitText = app.texts().find((t) => t.startsWith("Timer ticks: "));
  expect(afterWaitText).toBe(frozenText);

  // 4. Real OS system notification + burst rate limiter (5 / 5s).
  await app.press("id:card-btn-btn_notify_once");
  await app.waitFor("Notify: single=true");

  await app.press("id:card-btn-btn_notify_burst");
  await app.waitFor("text:/Notify: burst ok=[0-5] dropped=[1-6]/");

  // 5. Real clipboard image write/read + base64 fs + multipart & bodyFile upload.
  await app.press("id:card-btn-btn_img_pipeline");
  await app.waitFor("text:/Image: OK 32x32 b64=true/");
  await app.waitFor("text:/Upload: mp=true raw=true bytes=\\d+/");

  const previewLayout = app.layout("id:card-node-preview_img");
  expect(previewLayout).not.toBeNull();
  expect(previewLayout!.width).toBeGreaterThan(0);
  expect(previewLayout!.height).toBeGreaterThan(0);

  // Capture light & dark mode screenshots of the real Windows host window.
  await app.wait(150);
  await app.screenshot(".nsh/test-screenshots/v060-apis-light.png");
  await app.setColorScheme("dark");
  await app.wait(150);
  await app.screenshot(".nsh/test-screenshots/v060-apis-dark.png");
});
