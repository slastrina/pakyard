# Translations

One file per language. The English text is the key, its translation the value:

```js
"{} updates waiting": "{} Updates verfügbar",
```

- `{}` is a part that changes (a number, a name). Keep as many as the English has. When your
  language needs them in another order, number them: `"{2} … {1}"`.
- Leave out what you're unsure of: anything missing stays in English.
- Names of apps and packages, versions, logs and release notes are never translated.
- To add a language, copy a file, translate the right-hand side, and add its code and name to
  `LANGUAGES` in `../i18n.js`.

`node scripts/check-i18n.mjs` checks the files. The first versions were machine-made: if
something reads oddly to you, a pull request is very welcome.
