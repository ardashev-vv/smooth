# iCloud Calendar in Home

Use a separate test calendar in iCloud for your first run. On the iPhone, make sure the calendar is visible
in the Calendar app and that the event belongs to that iCloud calendar.

1. With two-factor authentication enabled, create an [app-specific password](https://support.apple.com/en-us/102654)
   for Smooth at [account.apple.com](https://account.apple.com/). Keep your main Apple Account password private.
2. Open **Settings → Weather and accounts → Calendars → iCloud → Connect**. Enter the Apple Account email and
   the app-specific password in the Windows prompt. Use the four groups with hyphens as Apple displays them.
3. Choose a writable event calendar. You do not need a public link. An existing `.ics` subscription stays read-only.
4. In Home, use the button next to the calendar input to switch between **iCloud** and **This PC**.
   The button shows the current destination. Original events and subscribed calendars stay in the local view.
   Selecting **This PC** keeps the connection. To stop it, disconnect in settings.

## Working with events

- Enter a title to create an all-day event on the selected day. “Lunch tomorrow 13:00” creates a one-hour appointment.
- The pencil opens the title, start and end. Use `YYYY-MM-DD HH:MM` on both sides for an appointment, or just
  `YYYY-MM-DD` on both sides for an all-day event. The last date is included. Save with Enter or the Save button.
- Use × and confirm to remove an event from iCloud. A lock marks read-only events, including recurring series,
  meetings with guests and events that cannot be safely rewritten. Use Apple Calendar to change those.
- Up to four events fit at a time. When there are more, click the page counter in the month heading.
  At high display scaling Smooth can shorten the list or temporarily hide the player or timer to keep the input visible.
- The status icon opens the account settings. While Smooth runs, it checks for updates about every two minutes
  and after your changes. **Sync now** also reloads available calendars. No connected calendar means no poll timer.

## What is stored and sent

Smooth uses [CalDAV](https://www.rfc-editor.org/rfc/rfc4791) over HTTPS directly with Apple's CalDAV servers.
The app-specific password can grant broader access than the selected calendar. The local selection limits what
Smooth reads and edits. The Windows prompt does not ask for your main Apple password. Smooth skips clipboard
history capture while that prompt is open. Clipboard tools may already have saved anything copied earlier.

`icloud.dpapi` in the Smooth data folder holds the account details, calendar names and identifiers, event titles,
places, times, revisions and unsent edits, protected with the current Windows user's DPAPI. Programs running
as that user may be able to read it. Full calendar resources are received for the selected window and requested
again when editing. The original notes, guests, attachments and alarms are not kept in this cache.
Keeping Smooth data during uninstall keeps the file. **Disconnect** removes the local account file.
To revoke the password at Apple, go to the app-specific password list.

## Offline work and conflicts

The clock marks a pending edit. Smooth queues up to 32 changes. Each appointment can have one pending change.
The queue is saved before network requests. Creation uses a stable resource name and UID. Changes and removals
require the original ETag. If the event changed on another device, the local edit is held for review.
Click the row status icon and choose **Copy** to preserve its title and dates before discarding.
**Discard** drops all remaining edits for this account.
It cannot undo operations already accepted by Apple. Resolve the queue before changing calendars or disconnecting.
After losing a creation reply, Smooth looks up the original UID. If it is gone, Smooth holds the change for review
instead of creating it again. A process killed during a write may have no record that the request went out.

The cached window initially covers 120 days before today and 366 days starting today. Navigating to a distant
date loads another window. Only cached dates can be viewed offline. Very large calendars can exceed the
16 MiB response limit or 20,000 occurrences per window. A failed refresh leaves the previous snapshot in place.
Appointments use the PC's local clock. New timed events are stored in UTC. A local clock time which occurs twice
or is skipped at a daylight saving transition cannot be entered without ambiguity.

## Check with a disposable calendar

1. Add an all-day event on the iPhone and a timed event in Home. Check both devices after refreshing.
2. Change a title, move an appointment and edit a multi-day event. Check the duration, last day, notes and alarm.
3. Verify that a recurring event is locked. Verify a separate confirmed deletion in both directions.
4. Make a change offline, restart and reconnect. Verify a single copy. Repeat after changing the same appointment
   on the iPhone. Check that the phone version survives, then review and discard the pending change.
5. Switch to **This PC** and check the original events. Disconnect and revoke the test password at Apple.
