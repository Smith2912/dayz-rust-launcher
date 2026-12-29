# Publish a DayZ server mod list

Use this when your server's Steam query cannot fit all client mods. The script writes a static JSON file. It does not install a DayZ mod, change the server configuration, start a web service or upload anything.

## Generate the file

Run PowerShell in the server directory. Pass the same client mod folders in the same order as your server's **-mod** argument. Use the public IPv4 address and the externally visible game and Steam query ports. Leave server-only **-serverMod** folders out. Each folder must contain a meta.cpp with a nonzero Workshop publishedid. Choose an existing destination directory.

```powershell
.\Publish-DayZMods.ps1 -ServerIp 192.0.2.1 -GamePort 2302 -QueryPort 27016 -Mod '@CF;@ExampleMod' -OutputFile 'C:\Web\dayz\mods.json'
```

For very large lists use **-IdFile** instead of **-Mod**. Supply a UTF-8 text file of Workshop numbers in load order, separated by whitespace, commas or semicolons. Repeated and invalid IDs stop publication and leave a previous file intact.

```powershell
.\Publish-DayZMods.ps1 -ServerIp 192.0.2.1 -GamePort 2302 -QueryPort 27016 -IdFile '.\client-ids.txt' -OutputFile 'C:\Web\dayz\mods.json' -ValidHours 48
```

## Make it available

1. Serve only the generated JSON from a trusted HTTPS host you administer. Keep server credentials, configuration and logs outside the public directory. The file contains only endpoint information, UTC timestamps and ordered Workshop IDs.
2. Refresh the file at every mod change and before it expires. The default lifetime is 24 hours. **-ValidHours** accepts 1 to 168. For example, refresh every 12 hours with the default lifetime. Set HTTP caching to revalidate on each request.
3. Give players the direct HTTPS URL. In this launcher, open the server setup dialog and choose **Manifest URL → Save and check** after pasting it. The URL must work without redirects, credentials, query strings or fragments. It is stored against this server's IP and ports. No URL is inferred from untrusted game-server text.
4. Verify the displayed count and order. A mismatch, expired file or failed download blocks automatic setup. Update the manifest or remove its URL in setup. A missing server response still requires a retry or a manual list.

## File format

The example uses reserved documentation addresses and illustrative Unix timestamps. Generate fresh timestamps before use.

```json
{"schema":1,"server":"192.0.2.1:2302","queryPort":27016,"generatedAt":1797891506,"expiresAt":1797977906,"mods":[1559212036,1565871491]}
```

The launcher accepts up to 16 MiB of decoded JSON, with no separate mod count cap. IDs are unique unsigned integers in exact client load order. The launcher checks the game endpoint, query port, schema, lifetime, count and the relative order of all received IDs. An ordinary complete reply must match. For overflow, the manifest may fill missing records and extend the server's published list. Every chosen mod still passes through Steam and local file verification.

## Optional verified server card

Server owners can attach an optional `"card"` object inside the same schema-1 manifest to show players verified community info right inside Join Review and on expanded server rows. Leave the flags off to produce the exact minimal format above.

```powershell
.\Publish-DayZMods.ps1 -ServerIp 192.0.2.1 -GamePort 2302 -QueryPort 27016 -IdFile '.\client-ids.txt' -OutputFile 'C:\Web\dayz\mods.json' `
  -Tagline 'Vanilla+ Chernarus · Active admins · 1PP' `
  -Discord 'https://discord.gg/example' `
  -Website 'https://server.example' `
  -WipeSchedule 'First Friday monthly' `
  -LastWipe '2026-12-04' `
  -NextWipe '2027-01-01' `
  -Rules @('No cheating or exploiting','Respect safe zones','No base blocking')
```

| Field | Limit | Validation |
|---|---|---|
| `tagline` | 140 chars | Plain text, control characters stripped |
| `discord` | 256 chars | Must be `https://discord.gg/...`, `https://discord.com/invite/...`, or `https://discordapp.com/invite/...` |
| `website` | 256 chars | Must be a public `https://` URL without credentials |
| `wipeSchedule`, `lastWipe`, `nextWipe` | 64 chars each | Plain text, control characters stripped |
| `rules` | Up to 8 lines, 120 chars each | Plain text, control characters stripped |

Invalid card fields are ignored without blocking the server's mod list. Server cards are only accepted from a user-pinned manifest URL and are never read from untrusted server names or tags.
