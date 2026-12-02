// The compute benchmark of `guests/tpl-widget` (`bench_compute`) in JavaScript: the
// same sieve, sort, JSON round trip and string hashing, giving the same checksum.
globalThis.__bench = (n) => {
  const sieve = new Uint8Array(n + 1);
  let primes = 0;
  for (let i = 2; i <= n; i++) {
    if (!sieve[i]) {
      primes++;
      for (let j = i * i; j <= n; j += i) sieve[j] = 1;
    }
  }
  let x = 12345;
  const v = [];
  for (let i = 0; i < Math.floor(n / 8); i++) {
    x = (Math.imul(x, 1103515245) + 12345) >>> 0;
    v.push(x >>> 8);
  }
  v.sort((a, b) => a - b);
  let sum = primes;
  for (let i = 0; i < v.length; i += 1000) sum = (sum + v[i]) >>> 0;
  const objs = [];
  for (let i = 0; i < Math.floor(n / 200); i++) {
    objs.push({ id: i, name: `item-${i}`, tags: ["a", "bb", "ccc"], v: i * 1.5 });
  }
  const back = JSON.parse(JSON.stringify(objs));
  for (const o of back) sum = (sum + o.id) >>> 0;
  let s = "";
  for (let i = 0; i < Math.floor(n / 100); i++) s += "piece-" + i;
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619) >>> 0;
  return (sum + h) >>> 0;
};
