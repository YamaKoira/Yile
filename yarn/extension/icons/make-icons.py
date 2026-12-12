STATES = {  # ball, wraps (darker)
    "idle":     ("#a7a5b0", "#6f6d7a"),
    "working":  ("#f5a03a", "#b5651a"),
    "finished": ("#4cc76a", "#278443"),
    "error":    ("#ef5350", "#a3262a"),
}
TRAYS = {"dark": "#ece6da", "light": "#3b3946"}   # toolbar theme -> tray colour
def svg(ball, wrap, tray):
    cx, cy, r = 16, 15.6, 7.9
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32">
  <defs><clipPath id="b"><circle cx="{cx}" cy="{cy}" r="{r}"/></clipPath></defs>
  <circle cx="{cx}" cy="{cy}" r="{r}" fill="{ball}"/>
  <g clip-path="url(#b)" fill="none" stroke="{wrap}" stroke-width="1.15" stroke-linecap="round">
    <!-- band wound across the top -->
    <path d="M7.5 12.6 C 11.5 9.6, 17.5 9, 24 11.4"/>
    <path d="M7.4 15.4 C 11.8 12.4, 18.2 11.8, 24.6 14.4"/>
    <!-- band wound up the left side -->
    <path d="M10.6 23 C 9.4 18.6, 10.6 12.6, 14.4 8"/>
    <path d="M13.6 24 C 12.4 19.4, 13.6 13.8, 17.2 9.4"/>
    <!-- band wound around the lower right -->
    <path d="M24.4 14.8 C 21.4 17.2, 19.8 20.4, 19.6 24"/>
    <path d="M24.6 18.4 C 22.6 19.8, 21.8 21.8, 21.8 23.8"/>
  </g>
  <path d="M3.2 18.8 Q3.2 17.2 4.6 17.2 Q6 17.2 6.3 18.6 L7.1 21.6 Q7.4 22.6 8.4 22.6 L23.6 22.6 Q24.6 22.6 24.9 21.6 L25.7 18.6 Q26 17.2 27.4 17.2 Q28.8 17.2 28.8 18.8 L28.8 25 Q28.8 28.2 25.6 28.2 L6.4 28.2 Q3.2 28.2 3.2 25 Z" fill="{tray}"/>
  <path d="M22.4 20.4 C 24.2 19.4, 25.4 16.4, 27.4 16.3 C 29.4 16.2, 30.2 18.4, 30.1 21.6" fill="none" stroke="{wrap}" stroke-width="2.3" stroke-linecap="round"/>
  <path d="M22.4 20.4 C 24.2 19.4, 25.4 16.4, 27.4 16.3 C 29.4 16.2, 30.2 18.4, 30.1 21.6" fill="none" stroke="{ball}" stroke-width="1.5" stroke-linecap="round"/>
</svg>'''
for t, tray in TRAYS.items():
    for name, (b, w) in STATES.items():
        open(f"yarn-{name}-{t}.svg", "w").write(svg(b, w, tray))
