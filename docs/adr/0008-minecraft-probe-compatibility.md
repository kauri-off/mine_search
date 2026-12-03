# ADR 0008 Minecraft probe compatibility

Status: Accepted

## Frame limits and login compatibility

Cap incoming Status and Login frames at 128 KiB to bound allocation while allowing a maximal 32,767-unit protocol string at up to three UTF-8 bytes per unit plus framing.

The login probe encodes `LoginStart` according to the reported protocol version. The table records the fields sent after the username.

| Minecraft release | Protocol rule | Fields after username |
| --- | --- | --- |
| 1.20.2 and later | 764 and later | UUID |
| 1.19.3 through 1.20.1 | 761 through 763 | UUID-present flag and UUID |
| 1.19.1 and 1.19.2 | 760 | Signature-present flag set to false, UUID-present flag and UUID |
| 1.19 | 759 | Signature-present flag set to false |
| Earlier than 1.19 | Below 759 | None |

## Advanced Configuration and Play frame limits

Configuration can send registry data before Play, and the 1.16 through 1.20.1 Play login packets carry registry data themselves. These packets use the larger bounds verified against Mojang's frame and compression decoders in the supported releases. The three-byte length prefix in the vanilla frame decoder limits the wire body to 2,097,151 bytes. For compressed Play packets through 1.16.5, the legacy compression decoder caps the inflated body at 2 MiB. From 1.18.2 onward, use the 8 MiB declared-size ceiling in Mojang's `CompressionDecoder` for both Configuration and Play.

Check the wire length before allocating the frame and the declared inflated length before decompression. The zlib decoder also verifies that the output matches the declared length. The probe reads at most 128 frames per phase within the five-second profile attempt.

## Infer client mod requirements from status

A status response exposes hints about client requirements. Use known loader-name substrings, `forgeData` presence, and a nonempty legacy `modList` as positive signals. An empty compatibility placeholder does not establish a client requirement. Hybrid names alone do not add a positive signal.

Override a positive signal when the response contains a nonempty Forge channel list with every channel explicitly marked `required: false`. A truncated FML3 response can carry channel information in the binary `d` field, leaving the parsed channel array empty or absent. Legacy `modinfo` also lacks that channel array. Those cases give no basis for the override, so preserve any positive signal already found.
