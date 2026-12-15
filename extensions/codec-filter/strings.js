let selectedMessages = {};
let language = "en";

// Extension pages can use a locale that the browser UI itself does not offer.
async function initializeTranslations(select) {
  const request = path => fetch(browser.runtime.getURL(path)).then(response => response.json());
  const [locales, {displayLocale}] = await Promise.all([
    request("locales.json"), browser.storage.local.get("displayLocale")
  ]);
  const selected = Object.hasOwn(locales, displayLocale) ? locales[displayLocale] : null;
  language = selected?.tag ?? browser.i18n.getUILanguage();
  if (selected) {
    selectedMessages = await request(`_locales/${selected.tag.replaceAll("-", "_")}/messages.json`);
  }
  document.documentElement.lang = language;
  document.documentElement.dir = selected?.dir
    ?? (locales[Object.keys(locales).find(code =>
      locales[code].tag.toLowerCase() === language.toLowerCase() || code === language.split("-")[0])]?.dir ?? "ltr");
  select.replaceChildren(new Option(tr("browserLanguage"), ""));
  for (const [code, locale] of Object.entries(locales).sort(([, a], [, b]) => a.name.localeCompare(b.name))) {
    const option = new Option(locale.name, code);
    option.lang = locale.tag;
    select.add(option);
  }
  select.value = selected ? displayLocale : "";
  select.onchange = async () => {
    await browser.storage.local.set({displayLocale: select.value});
    location.reload();
  };
}

function tr(key) {
  return selectedMessages[key]?.message || browser.i18n.getMessage(key) || key;
}
