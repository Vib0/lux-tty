# Migrate with AI

Lux imports from MobaXterm, PuTTY and most other programs [directly](import.md). If you have your inventory listed elsewhere, an AI assistant such as Claude or ChatGPT can turn it into a file Lux can import.

**Before you paste anything:** remove passwords and keys. Server names and addresses go to the AI provider, so check that you're allowed to share them.

## Turn a list into a file for Lux

Copy this prompt and add your list below it:

```text
Turn the list of servers below into CSV with exactly this header line:
name,address,port,user,folder,jump,tag,protocol

- One server per line. Only address is required, leave unknown fields empty.
- protocol is ssh, rdp or vnc.
- folder groups servers. Use / for subfolders.
- jump is the name of the server to connect through.
- tag is prod, test or home.
- Put quotes around values that contain a comma.
- Don't invent values and don't include passwords.

Reply with the CSV only.
```

The answer looks like this:

```csv
name,address,port,user,folder,jump,tag,protocol
gate,gate.example.com,,me,,,,ssh
db-1,10.0.0.5,,admin,Databases,gate,prod,ssh
win-1,10.0.0.20,,administrator,Windows,,test,rdp
```

Save it as `hosts.csv`, press Ctrl+Shift+P and choose "Import file…". Lux shows what it found before adding anything.

## Let an agent keep the list up to date

An agent with access to your files, such as Claude Code, can edit `hosts.toml` itself. Where it is, is listed under [Settings](settings.md#where-the-files-are). Back the file up first, then tell the agent:

```text
Read https://github.com/Vib0/lux-tty/blob/main/docs/hosts/generate.md and
https://github.com/Vib0/lux-tty/blob/main/docs/hosts/fields.md first and follow
the rules there. Then add the servers from <your source> to my Lux hosts.toml,
in a folder of their own. Show me the changes before you write them.
```
