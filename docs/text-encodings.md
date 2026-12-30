# Text encodings

Watch Tower reads logs in UTF-8, UTF-16, UTF-32 and many older encodings. The status bar shows the one used for the open log.

UTF-16 and UTF-32 logs that start with a byte order mark, as most do, are detected when you open them. Everything else is read as UTF-8.

## Choosing an encoding

If a log shows `�` or `\u{0000}` where there should be text, it's probably in an encoding that can't be detected. To choose the right one, click the encoding in the status bar, or use View > Text Encoding.

The log is read again, and its search runs again in the new encoding. Your choice is remembered for as long as the tab is open, including after a restart. **Detect Automatically** undoes it.

You can also give the menu a [keyboard shortcut](shortcuts.md): its id is `log.encoding`.

## Supported encodings

| For | Encodings |
| --- | --- |
| Any language | UTF-8, UTF-16 LE and BE, UTF-32 LE and BE |
| Western European | Windows-1252, which also covers ISO 8859-1 text |
| Central European | Windows-1250 |
| Cyrillic | Windows-1251, KOI8-R, IBM866 |
| Greek | Windows-1253 |
| Turkish | Windows-1254 |
| Baltic | Windows-1257 |
| Hebrew | Windows-1255 |
| Arabic | Windows-1256 |
| Japanese | Shift JIS, EUC-JP |
| Simplified Chinese | GBK, GB18030 |
| Traditional Chinese | Big5 |
| Korean | EUC-KR |
| Thai | Windows-874 |
| Vietnamese | Windows-1258 |

A log is read in one encoding from start to end, so a file that mixes several won't show correctly throughout.
