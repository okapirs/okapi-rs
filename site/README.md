# The website of okapi-rs

A static page without dependencies, cookies or files from other servers.

```sh
python3 site/build.py                       # writes site/dist
python3 -m http.server -d site/dist         # http://localhost:8000
```

| File | |
| --- | --- |
| `data.json` | Address of the site, supported formats and all times, taken from the [README](../README.md) |
| `index.html` | The text, with `{{names}}` that `build.py` fills in |
| `demo/` | The example document and what okapi-rs made of it |
| `static/` | Copied as it is: style, scripts, fonts and images |

After a change in `data.json`, look for the names of the formats and "seven formats" in
`index.html` too. A format whose `extract` or `merge` is not `yes` shows that text instead.

To make the example again after a change in the filters, translate the `<target>` elements in
between:

```sh
cd site/demo
okapi-rs extract page.html -sl en -tl pl
okapi-rs merge page.html page.html.xlf
```

`static/social.png` is a picture of `social.html`:

```sh
cd site
google-chrome --headless --window-size=1200,630 --screenshot=static/social.png social.html
```

`Dockerfile` builds the page and serves it with nginx. Its context is the root of the repository:

```sh
docker build -f site/Dockerfile -t okapi-rs-site .
docker run --rm -p 8000:80 okapi-rs-site
```

The font is [Recursive](https://github.com/arrowtype/recursive), reduced to Latin letters, under
the [SIL Open Font License](static/fonts/OFL.txt).
