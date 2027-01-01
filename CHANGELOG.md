# Changelog

## 0.3.0

- Replace the pet's dashboard shortcut with a tabbed tools panel: Clipboard,
  Colors, Images, and Screenshots.
- Add a habit tracker with daily check-ins, streaks, and the last seven days.
  Habits can remind you at a set time, and reminders can be linked to a habit.
- Follow up on habits from the pet's bubble. From the second reminder on, the pet
  runs around the screen until you answer, then walks back.
- Split Settings into Pet, Bubble, Sound, and General tabs, and tidy every page
  around one card style with larger text.
- Add screen color picking and a scrollable color history with swatch backgrounds
  and click-to-copy codes.
- Add persistent clipboard text history, search, pause, removal, and clear all.
  Recognized color codes appear in both text and color history; copied images
  appear only in Screenshots.
- Add a 15-image holder with file drop, file selection, reusable native drag
  out, copy, removal, and clear all.
- Add an optional switch that saves images dropped directly on the pet.
- Add a separate five-image recent capture list with timestamps and a screenshot
  action. Capture clipboard images without monitoring screenshot folders.
- Keep tool panels attached as the pet moves and place the macOS tools in a
  nonactivating floating panel that can accompany the pet into fullscreen apps.
- Keep the dashboard available after closing it while the macOS pet is active.

### Release checks

- Build the frontend and run Rust formatting and tests.
- On macOS and Windows, verify text/color/image clipboard routing, pause/resume,
  image limits (15 held, 5 recent), independent clearing, persistence, and repeated drag out.
- Verify habit follow-ups, the running pet, and its return on each platform.
- Verify click versus drag on the pet, Escape/back navigation, screen picking,
  screenshot cancellation, and capture permissions.
- Verify fullscreen apps, multiple displays, mixed display scaling, and the menu
  near every screen edge. Native UI checks are required on each release platform.
