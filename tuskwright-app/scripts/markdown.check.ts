// npm test: agent text must not run or load anything.
import assert from 'node:assert';
import { markdown } from '../src/lib/markdown.ts';

const h = (t: string) => markdown(t);
assert.ok(!h('<script>alert(1)</script>').includes('<script'));
assert.ok(!h('hi <img src=x onerror=alert(1)> there').includes('<img'));
assert.ok(!h('![x](http://evil/pixel.png)').includes('<img'));
assert.ok(!h('[go](javascript:alert(1))').includes('href'));
assert.ok(h('[docs](https://example.com/a?b=1&c=2)').includes('<a href="https://example.com/a?b=1&#38;c=2">docs</a>'));
assert.ok(!h('[x](https://a" onmouseover="alert(1))').includes('" onmouseover'));
const code = h('```sql\nSELECT \'<b>\' FROM t;\n```');
assert.ok(code.includes('class="code"') && code.includes('&#60;b&#62;') && code.includes('>sql<'));
assert.ok(h('**bold** and `x`').includes('<strong>bold</strong>'));
assert.ok(h('| a | b |\n|---|---|\n| 1 | 2 |').includes('<table>'));
assert.ok(h('- one\n- two').includes('<li>one</li>'));
console.log('markdown ok');
