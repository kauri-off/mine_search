# Minecraft probe development matrix

This reference records configurations and expected observations from a frozen research prototype based on the code before PR #22 at `834255b`. The production worker classifies terminal login replies and retains disconnect reasons. Profile decoding in this matrix belongs to the research prototype. Advanced is a future design only.

## Tested configurations

The JDK column gives the major version used for each scenario. The compression column gives the configured `network-compression-threshold` in bytes. `-1` disables compression. The two restricted Vanilla 1.20.4 scenarios reached their terminal replies before any compression negotiation. `Set Compression`, when sent, precedes the first terminal reply.

| Minecraft release | Server or loader | Protocol | JDK | Authentication | Whitelist | Configured compression | First terminal reply |
| --- | --- | ---: | ---: | --- | --- | ---: | --- |
| 1.7.2 | Vanilla | 4 | 17 | Offline | Off | -1 | Login Success |
| 1.7.10 | Vanilla | 5 | 17 | Offline | Off | -1 | Login Success |
| 1.12.2 | Vanilla | 340 | 17 | Offline | Off | 0 | Login Success |
| 1.13 | Vanilla | 393 | 17 | Offline | Off | 32 | Login Success |
| 1.15.2 | Vanilla | 578 | 17 | Offline | Off | 0 | Login Success |
| 1.16 | Vanilla | 735 | 17 | Offline | Off | 256 | Login Success |
| 1.16.5 | Vanilla | 754 | 17 | Offline | Off | -1 | Login Success |
| 1.18.2 | Vanilla | 758 | 17 | Offline | Off | 32 | Login Success |
| 1.19 | Vanilla | 759 | 17 | Offline | Off | 256 | Login Success |
| 1.19.2 | Vanilla | 760 | 17 | Offline | Off | 0 | Login Success |
| 1.20.1 | Vanilla | 763 | 17 | Offline | Off | 0 | Login Success |
| 1.20.2 | Vanilla | 764 | 17 | Offline | Off | 32 | Login Success |
| 1.20.4 | Vanilla | 765 | 17 | Offline | Off | -1 | Login Success |
| 1.20.4 | Vanilla | 765 | 17 | Online | Off | 256 | Encryption Request |
| 1.20.4 | Vanilla | 765 | 17 | Offline | On, empty | 256 | Disconnect |
| 1.20.6 | Vanilla | 766 | 21 | Offline | Off | 0 | Login Success |
| 1.21.1 | Vanilla | 767 | 21 | Offline | Off | 256 | Login Success |
| 1.21.3 | Vanilla | 768 | 21 | Offline | Off | 0 | Login Success |
| 1.21.11 | Vanilla | 774 | 21 | Offline | Off | -1 | Login Success |
| 26.1.2 | Vanilla | 775 | 25 | Offline | Off | -1 | Login Success |
| 26.2 | Vanilla | 776 | 25 | Offline | Off | 0 | Login Success |
| 1.20.1 | Forge 47.4.29, no added mods | 763 | 17 | Offline | Off | 256 | Login Success |
| 1.21.1 | Fabric Loader 0.20.1, no Fabric API | 767 | 21 | Offline | Off | 0 | Login Success |
| 1.21.1 | Fabric Loader 0.20.1 with Fabric API 0.116.17+1.21.1 | 767 | 21 | Offline | Off | 0 | Login Success |

Forge advertised FML3 `forgeData` and triggered the status `requires_mods` heuristic. Both Fabric configurations returned Vanilla status and left the heuristic false. Play permission levels and compulsory client mods remain unverified. Login Plugin Request was absent from the JAR runs.

## Local development and acceptance

Run real Minecraft server JAR checks strictly as local **DEVELOPMENT** configurations. Bind each server to `127.0.0.1` and point the probe only at that loopback listener. Start each case in a clean server working directory with its own world, configuration, whitelist and mods. Explicitly accept the Minecraft EULA for the local server before startup. Use official Mojang and loader artifacts, including the official Fabric API for its row. Verify Vanilla downloads against the SHA-1 in Mojang’s release metadata. Base protocol expectations on first-party sources and independently observed local packets.

Use a controlled synthetic profile with a known expected offline name and UUID. Set `online-mode`, `white-list`, and `network-compression-threshold` per row. Leave the whitelist empty in the enabled scenario. The local fixtures set `enforce-secure-profile=false` where supported. Queue JAR runs through `workq`, wait until each server is ready, and shut it down after each case, including on failure or timeout. Keep empirical reports, local configuration, worlds, synthetic identity values, captures, logs, and generated artifacts in ignored local storage or outside the checkout.

Accept a case when it meets all applicable checks.

1. The probe and independent status capture agree on the reported version name and protocol. The protocol matches the row and the probe receives a Pong.
2. Use the reported protocol for the Login handshake and `LoginStart`. For Login Success rows with a nonnegative threshold, expect `Set Compression` with the configured value and decode subsequent frames using the negotiated framing. Expect no `Set Compression` for `-1` or before the two other 1.20.4 terminal replies.
3. Stop at the first Login Success, Encryption Request, or Disconnect and match the packet type to the row. Classify these as offline success, an online authentication challenge, or a rejected login, respectively. Check the configured whitelist state directly on the development server. To isolate the cause of a refusal in a follow-up check, toggle only the whitelist setting and check for Login Success with the same profile when the whitelist is off. Treat the disconnect message and translation key as diagnostic context.
4. For the research prototype, each Login Success yields the configured synthetic name and expected offline UUID after decoding the release’s profile format. Encryption Request and Disconnect yield no profile.
