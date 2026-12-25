{
  const room = document.documentElement
  document.getElementById('light').onclick = () => {
    const lit = room.classList.toggle('lit')
    lit ? localStorage.setItem('lit', '1') : localStorage.removeItem('lit')
  }
  const find = document.getElementById('find'), found = document.getElementById('found')
  const menu = document.getElementById('menu')
  find.oninput = () => {
    const words = find.value.toLowerCase().split(/\s+/).filter(Boolean)
    const has = text => words.every(w => text.toLowerCase().includes(w))
    // Matches in a heading come first.
    const hits = words.length ? PAGES.filter(([, at, text]) => has(at + ' ' + text))
      .sort((a, b) => has(b[1]) - has(a[1])).slice(0, 12) : []
    found.replaceChildren(...hits.map(([url, at]) => {
      const li = document.createElement('li'), a = document.createElement('a')
      a.href = url
      a.textContent = at
      li.append(a)
      return li
    }))
    if (words.length && !hits.length) found.innerHTML = '<li>Nothing found</li>'
    found.hidden = !words.length
    menu.hidden = !!words.length
  }
  find.onkeydown = e => {
    if (e.key === 'Enter') found.querySelector('a')?.click()
  }
}
