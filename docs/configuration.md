# Configuration and data

## Shared Arko folder

Arko Studio shares sessions, keys, message history, and user themes with Arko in the terminal.
Set `ARKO_HOME` to choose the data folder. Otherwise, Arko uses the platform's data directory.

| Platform | Default Arko folder |
|---|---|
| Linux | `$XDG_DATA_HOME/arko`, or `~/.local/share/arko` |
| macOS | `~/Library/Application Support/arko` |
| Windows | `%LOCALAPPDATA%\arko` |

Only one app can have a session open at a time. To switch apps, close the session in one before
opening it in the other.

Arko Studio adds these files and folders to the shared folder:

| Path | Contents |
|---|---|
| `studio.json` | App preferences and window layout |
| `studio-drafts.json` | Unsent message drafts |
| `studio-notifications.json` | Notification history and the list of sessions marked with a dot |
| `themes/` | User color themes available in both apps |
| `fonts/` | Font files added in Settings |
| `studio-writing/` | Learned vocabulary and words added to the dictionary |

## Settings

Use **Settings** to change the appearance, input options, and defaults for new sessions.

To change settings in an open session, click its title to open **Session info**. For example,
you can choose whether the agent that started a worker gets a copy of your messages to that
worker. You can also review and remove notes the main agent keeps for the session.

If you use a ChatGPT login, **Context window** in **Session info** lets you increase the context
window for the main agent's OpenAI model. The maximum is 872k tokens on GPT-5.6 and GPT-6 models.
Like `/context-window`, this setting applies to every session. See
[Arko's guide to ChatGPT logins](https://github.com/mesa-hills-research/arko/blob/master/docs/chatgpt-logins.md#context-window).

### Models & accounts

**Settings › Models & accounts** lists the credentials Arko found. Add or replace keys here to
save them in your system keyring (Keychain on macOS, Credential Manager on Windows, or Secret
Service on Linux). Arko checks the keyring before it checks environment variables. If the
keyring is unavailable, set the keys in the environment you launch Arko Studio from. Restart
the app to pick up the changes.

Arko uses your existing ChatGPT and Claude Code logins. You can add several ChatGPT logins
(one Codex `auth.json` per login). When a login reaches its limit, Arko switches to the next one
in the list. Use **Make first** to move a login to the top or **Remove** to take it off the list.
See [Arko's documentation](https://github.com/mesa-hills-research/arko) for providers and
credential discovery.

### Worker profiles

The main agent can start workers from profiles. Each profile is a Markdown file that specifies a
model, effort level, and instructions. Arko Studio and the terminal app both read the `profiles`
folder in your Arko data folder. Use **Settings › Worker profiles** to add, edit, duplicate, or
delete your profiles.

The page also lists read-only profiles from `.arko/profiles` in recent projects and repositories.
If a project still has an `.agents/profiles` folder, the page identifies profiles from that folder.

Under **Where profiles are kept**, two switches control which project files git ignores and
where Arko looks for profiles:

- **Keep agents' project files out of git** makes git ignore skills, MCP servers, and profiles that
  agents save in a project's `.arko` folder. Changing this setting adds or removes Arko's
  `.gitignore` in that folder for each open session's project. The sessions' web pages reflect
  the change.
- **Read the repository’s profiles** also loads profiles from the repository root if the project
  is in a subfolder of a git repository.

The main agent saves profiles for the current project unless it specifies another scope. It asks
first if git would track the folder, the project is outside a git repository, or a link takes the
folder outside the project. It also asks if the project is a general folder like your home folder
or the profile is for all projects. See [Arko's documentation](https://github.com/mesa-hills-research/arko)
for the file format.

### Sessions

Use **Settings › Sessions** to set defaults for new sessions. The worker settings include:

| Setting | Effect |
|---|---|
| **Models for workers** | Choose who picks each worker's model. |
| **Worker billing** | Decide whether workers can run on models billed per token. By default Arko asks you first. |
| **Daily API budget** | Prevent new workers from starting on API models once the day's API spending reaches $10. Off by default. |
| **Worker depth** | Set the maximum number of levels of workers. |
| **Worker retry cap** | Fail a worker after 10 consecutive failed model requests. Off by default. |
| **Message copies** | Send a copy of each message you send a worker to the agent that started it. Off by default. |

Until you set **Worker billing** or **Daily API budget** here, Arko uses `ARKO_WORKER_BILLING`
and `ARKO_API_BUDGET` for the respective settings.

#### Tools

Choose how agents use tools in new sessions:

- **Classic** lets agents call one tool at a time.
- **Both** also offers `run_code`. Agents can write JavaScript that calls their tools.
- **Code** requires agents to use code for file access, shell commands, and searches.

Until you choose a mode, Arko uses `ARKO_TOOLS` if set and **Classic** otherwise. For an open
session, change the mode in **Session info** or enter `/tools classic`, `/tools both`, or
`/tools code` in the message box.

Arko Studio runs the JavaScript in a child process. See
[Arko's code mode guide](https://github.com/mesa-hills-research/arko/blob/master/docs/code-mode.md).

#### Names

**Named by** has two options. **First words** uses the start of the first message up to 30
display columns. **A model** sends the first message to the model's provider in the background.

You can use Haiku 5.5 on your Claude plan or GPT-6 Luna on your ChatGPT plan. The same models are
available with an Anthropic or OpenAI API key respectively. Both API options bill per token and
are off by default.

Use the checkboxes to enable options and the arrows to set the order. If an option is unavailable,
Arko shows what's missing. It tries the next option if a request fails, returns no usable name,
or sends nothing for two minutes. Arko lets a request continue as long as it's making progress.
If none of the options work, the first words remain the name.

Arko never replaces a name you give the session. If the model returns a name after you close the
session, Arko saves it for the next time you open it. The terminal app reads the same setting
from `session-names.json`. Use `/session-names` to change it there.

### Extensions

**Settings › Extensions** lists the MCP servers and skills available to sessions. Under
**Approvals**, choose what agents may add without asking. The web pages of open sessions show
changes immediately.

- **Ask before adding MCP servers** is on by default. Arko asks you to confirm before turning
  it off.
- **Review project skills** requires agents to ask before saving a skill in the project.

For each skill or server an agent added, the page shows when and why. To remove one, click
**Remove** and confirm. Agents add project servers to `.arko/mcp.json`. The page lists both
`.arko/mcp.json` and `.mcp.json` for each recent project. You can see Arko's saved answer for
each file and clear it with **Forget answer**.

A skill is a folder with a `SKILL.md`, or a Markdown file, whose front matter gives its name and
description. A skill named like an earlier one gets a number (`pdf-2`), and the same skill found
twice is read once.

You can switch all built-in skills on or off together or change them individually. Until you use
a switch, Arko follows the corresponding `ARKO_BUILTIN_SKILLS` or `ARKO_BUILTIN_SKILLS_OFF`
setting. Changes apply when you open or resume a session. Open sessions keep their current skills.

By default, each open Agent session runs its own copy of every MCP server, so close sessions you
aren't using. Chat sessions run none. A launcher like `npx -y` adds a wrapper process per copy.
Running `node path/to/server.js` directly uses fewer processes.

For servers marked `"shared": true`, sessions in one app share a copy if the expanded command,
arguments, executable, environment, and working directory match. Only share servers that keep no
state specific to a client or session.

If the agent gives a worker only some of its skills or MCP servers, the workers panel shows the
counts (for example, "cc:sonnet · xhigh · impl-light · 2 skills · no MCP"). Hover to see the names.

### Notifications

Use **Settings › Notifications** to choose which events trigger notifications and whether to play
a sound. Each notification names its session. Click it to open the session.

Arko Studio keeps a history of all enabled notifications, even when the app was in front and no
pop-up appeared. Open the history from the unread count in the status bar, **View › Notifications**,
or Ctrl+Shift+M (Cmd+Shift+M on macOS). The latest 200 notifications persist across restarts.
Opening a session marks its notifications as read.

When a worker stops, the notification gives the reason (for example, an expired login or a usage
limit). You won't get this notification if you stopped the worker in Arko Studio or closed its
session. For workers started by other workers, you get notifications for failures and stops but
not reports.

A dot in the sidebar marks activity in a session you're not viewing. It appears when a turn
finishes, the agent asks a question or requests approval, a worker started by the main agent
reports, or any worker fails or stops. The dot appears even if those notifications are off.
Opening the session clears the dot. A collapsed folder also shows a dot if any session inside
has one.

### Web page

Use **Settings › Web page** to control sharing. A session link works once and expires after
10 minutes. When a device opens the link, you must approve it before it can read the conversation,
send messages and commands, answer questions, or stop turns. **New key** invalidates the old links
and disconnects all devices. The page isn't encrypted, so share it only on networks you trust.

## Dictation

Click the microphone to the left of **Send** to start dictating. Click it again to stop. You can
also hold the button while you speak and release it to stop. Arko Studio recognizes speech on your
computer and inserts the text in the message box.

Press Esc to cancel. This removes the dictated text unless you've edited the message since.

By default, the first time you record without a speech model, Arko Studio asks before downloading
one to `models/speech/` in the Arko data folder. The terminal app uses the same model. Set the
model and language in `dictation.json` in the Arko data folder. See
[Arko's dictation guide](https://github.com/mesa-hills-research/arko/blob/master/docs/dictation.md).

## Logs

**Help › Open logs folder** opens the app's log folder.

| Platform | Log folder |
|---|---|
| Linux | `$XDG_STATE_HOME/com.mesahillsresearch.ArkoStudio`, or `~/.local/state/com.mesahillsresearch.ArkoStudio` |
| macOS | `~/Library/Logs/com.mesahillsresearch.ArkoStudio` |
| Windows | `%LOCALAPPDATA%\com.mesahillsresearch.ArkoStudio` |

Release builds write `arko-studio.log` and keep the previous run's log as `arko-studio.old.log`.
Debug builds write app logs to the terminal. The engine writes `engine.log` in the log folder.
The app's log level defaults to `info`. Set `RUST_LOG` to change it.
