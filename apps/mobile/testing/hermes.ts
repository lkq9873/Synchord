/**
 * The phone runs on Hermes, whose Intl has Collator, DateTimeFormat and
 * NumberFormat alone. The tests take the rest away, so a screen that reaches
 * for one fails here, not by closing the app on the phone (the allowance
 * sheet's Intl.RelativeTimeFormat: tapping the ring closed the app).
 */
for (const name of ["RelativeTimeFormat", "PluralRules", "ListFormat", "DisplayNames", "Segmenter", "Locale", "DurationFormat"]) {
  Reflect.deleteProperty(Intl, name);
}
