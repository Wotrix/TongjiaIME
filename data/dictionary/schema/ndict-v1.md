# ndict v1

`ndict` is the read-only Runtime dictionary format. Text `.dict` and `.nlf`
files are Offline inputs only.

All integers are little-endian. The fixed 104-byte header contains `NIANDCT\0`,
format version, byte-order marker, dictionary type, entry/key counts, section
directory location, file size, source SHA-256, and a CRC32 of bytes following
the header. Runtime rejects a file when any of those structural checks fails.

The section directory uses fixed 40-byte records. Required sections are:

| Section | Element | Purpose |
| --- | --- | --- |
| `DatBase` | `uint32` | double-array trie base values |
| `DatCheck` | `uint32` | double-array trie parent values |
| `Terminal` | `NdictTerminalRecord` | entry range for a terminal state |
| `Entry` | `NdictEntryRecord` | UTF-8 word offset, length, frequency, flags, source |
| `WordBlob` | bytes | contiguous UTF-8 word data |
| `Metadata` | bytes | optional JSON build metadata |
| `PrefixTopKRange` | `NdictPrefixTopKRangeRecord` | per-state range into prefix candidates |
| `PrefixTopKEntry` | `uint32` | global `Entry` indices, already ranked |
| `EntryTerminalState` | `uint32` | DAT terminal state for each `Entry` |
| `JianpinIndex` | `NdictJianpinRecord` | sorted first-letter-per-syllable entries |
| `JianpinBlob` | bytes | ASCII jianpin and full-pinyin strings |

State `1` is the trie root. For ASCII pinyin character `c`, the transition is
`base[state] + (c - 'a' + 1)` when the corresponding `check` value equals the
current state. Runtime uses direct pointers into the mapped resource and does
not materialize all entries in maps or vectors.

`PrefixTopKRange`, `PrefixTopKEntry`, and `EntryTerminalState` are emitted as
one all-or-nothing optional group. The builder stores the top 10 descendant
entries for every DAT state, ordered by frequency descending, UTF-8 word, then
pinyin. `StaticDictionary::search_prefix(prefix, limit)` reads only that
state's bounded range when `limit <= 10`; it reconstructs each candidate's
pinyin from its terminal state. This makes the normal prefix path independent
of subtree size. Requests above 10, and legacy v1 assets without this optional
group, retain the exhaustive compatibility path.

`JianpinIndex` and `JianpinBlob` are a second all-or-nothing optional group.
Each 40-byte index record references an existing `Entry`, plus its ASCII
jianpin key and full pinyin in `JianpinBlob`. The builder derives the key from
the source syllable boundaries (`ni hao` becomes `nh`) and sorts records by
jianpin, frequency descending, UTF-8 word, then full pinyin.
`StaticDictionary::search_jianpin()` binary-searches the mapped index and
returns bounded results without rebuilding an in-memory index. Legacy v1
assets without this group remain loadable and report no jianpin candidates.

The format is intentionally platform-neutral. Platforms own file mapping and
provide a `MemoryView` through `IResourceProvider`; the core owns validation
and query logic only.
