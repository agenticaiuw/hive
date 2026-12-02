# THIS DOCUMENT SHOULD ONLY BE EDITTED BY A HUMAN

- We settled on having a headful desktop app instead of a headless one just because users expect apps to have an interface when they download one.
- We want to make sure Hive can also be used for local agentic development like T3 code where people can logged into all these different accounts including Codex, Claude Code, Google Antigravity.
- On the Macbook a worker should only takeover the user's native keyboard and mouse drivers only if necessary and hand it back (with a visual effect) as soon as it doesn't need it anymore. Using user's native keyboard and mouse driver should be the last resort, and the worker should not be running commands in the terminal when it's taking over the screen.
- The reason we want the worker to have access to the user's native keyboard and mouse driver is because many features only come from having this. <!-- TODO: need to look at what using the native driver really enables -->
- Ideally as the worker is doing work it should not interfere with user using the computer, so we could have a virtual monitor and give a workspace MEANWHILE having the desktop agents still have access to all of the user's apps, files, and sessions.
- There should be a shortcut to easily open up a floating window and just start speaking or typing to have agents do tasks for you.
- The setup process should not be a CLI to make sure it's confortable for the general public to use. 
- Downloading the Mac app should go to the Applications folder.
