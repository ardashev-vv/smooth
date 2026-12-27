# Todoist in Home

To try it, make an empty project in Todoist first. In the Todoist web app open
[Settings → Integrations → Developer](https://app.todoist.com/app/settings/integrations/developer).
In Smooth go to **Settings → Weather and accounts → Todoist → Connect**. Enter your personal API token
in the Windows password box. Choose the project. This works without registering an application or running a server.

Use **Todoist** and **This PC** next to the input to switch lists. Existing local tasks stay on this PC.
Switching lists changes the visible destination. To stop syncing, use **Disconnect** in settings.

- Add a task with Enter. “Call Sam tomorrow 15:00” sets a due time. A title alone creates an undated task.
- Click a row to complete or reopen it. The pencil changes just the title. Save with Enter or the check mark.
  The × button asks before deleting a task in Todoist.
- The lock marks recurring tasks, subtasks and detected parents. Manage them in Todoist.
  A full refresh lists active tasks. Completed items seen since then can be reopened until the next full refresh.
- The status icon leads to settings. An open project syncs about once a minute while Smooth runs and shortly
  after local changes. **Sync now** also reloads the project picker. There is no timer for a disconnected account.

## What is stored and sent

The [Todoist Sync API](https://developer.todoist.com/api/v1/) sends account-wide data, including task content
from other projects. Smooth filters it on the PC. Only the chosen project's tasks, account ID, project names
and IDs, cursor, queue and token are kept in `todoist.dpapi` in the Smooth data folder. Windows DPAPI protects
this file for the current Windows user. Software running as that user may still be able to read it.
The token has broader access than the selected project. Never post it in issues, screenshots or logs.
If you paste it, remember that other clipboard managers and Windows may retain a copy.
Smooth skips clipboard capture while its credential prompt is open. A token copied before the prompt may already be in history.

**Disconnect** removes this local account file. Keeping Smooth data during uninstall keeps the file.
To invalidate the token elsewhere, reset it in Todoist. Resetting also affects other clients using the old token.

## Offline work and conflicts

Changes are saved before being sent. The clock marks pending entries. A queued task cannot be changed again until it syncs.
The queue accepts up to 100 changes. Sync or explicitly discard the queue before changing projects or disconnecting.
**Discard** affects all still pending changes for this account, including changes made offline. It cannot undo accepted writes.

Smooth fetches phone edits before sending commands. Conflicting edits stay pending for review. Click the row status
icon and choose **Copy** to keep the draft title before discarding and reapplying a change.
Commands reuse their UUID on retry. An unsent creation at least
14 days old needs review because Todoist can forget earlier command UUIDs. Check whether it already exists before re-adding it.

Todoist does not provide an atomic revision check for these commands. A simultaneous edit or project move between
the final read and write may still win or be overwritten. Changes to hierarchy are only visible when the service
reports them. Manage complex tasks in Todoist. Personal and fully writable projects are supported.

## Check with a disposable project

1. Connect the empty project and add two identically named tasks in Smooth. Rename just one on your phone.
2. Sync, complete that row, check it on the phone and reopen it in Smooth. Check a dated task across a time-zone boundary.
3. Disconnect the network and add a task. Restart Smooth, reconnect and check that it appears only once.
4. While offline, request a deletion. Rename the task on the phone. Reconnect, check that the phone version survives,
   then discard the pending change. Check a separate confirmed deletion with no competing edits.
5. Switch to **This PC**, check the original local list, disconnect and verify the project still exists on the phone.
