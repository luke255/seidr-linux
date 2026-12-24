// Checks that the names in library/sorting.json sort the same by ICU, which is what Android sorts by.
import { readFileSync } from 'node:fs'
const { cases } = JSON.parse(readFileSync(new URL('../library/sorting.json', import.meta.url)))
const order = new Intl.Collator('en-GB', { sensitivity: 'accent' }).compare
let wrong = 0
for (const c of cases) {
  const icu = c.fn === 'nameOrder' ? [...c.in].sort(order) : c.fn === 'nameCompare' ? Math.sign(order(...c.in)) : undefined
  if (icu !== undefined && JSON.stringify(icu) !== JSON.stringify(c.out)) { wrong++; console.log('not as ICU has it:', c.in, 'Java', c.out, 'ICU', icu) }
}
console.log(wrong ? `${wrong} wrong` : 'names agree with ICU ' + process.versions.icu)
process.exit(wrong ? 1 : 0)
