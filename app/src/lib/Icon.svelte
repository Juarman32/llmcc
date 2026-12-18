<script lang="ts" module>
  // Iconos de trazo propios (24×24, estilo lineal). Solo los que usa la app.
  const paths = {
    pc: "M3 5h18v11H3zM8 20h8M12 16v4",
    sim: "M4 19V9M10 19V5M16 19v-7M22 19H2",
    engine: "M13 2 4 14h7l-1 8 9-12h-7z",
    library: "M4 4h4v16H4zM10 4h4v16h-4zM16.5 4.5l3.5 1-4 15-3.5-1z",
    focus: "M12 3v3M12 18v3M3 12h3M18 12h3M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8z",
    refresh: "M20 11a8 8 0 0 0-14.9-4M4 4v4h4M4 13a8 8 0 0 0 14.9 4M20 20v-4h-4",
    file: "M14 3H6v18h12V7zM14 3v4h4",
    upload: "M12 15V4M7 9l5-5 5 5M4 15v5h16v-5",
    download: "M12 4v11M7 10l5 5 5-5M4 15v5h16v-5",
    copy: "M9 9h11v11H9zM5 15H4V4h11v1",
    check: "M5 12.5l4.5 4.5L19 7.5",
    play: "M7 4.5v15l12-7.5z",
    stop: "M6 6h12v12H6z",
    chat: "M4 5h16v11H9l-5 4z",
    alert: "M12 3 2 20h20zM12 10v4M12 17.5v.5",
    info: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 11v6M12 7.5v.5",
    ok: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM8 12.5l3 3 5-6",
    x: "M6 6l12 12M18 6 6 18",
    cpu: "M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4",
    gpu: "M2 7h20v10H2zM6 17v3M18 17v3M8 12a2 2 0 1 0 4 0 2 2 0 0 0-4 0M15 10h3M15 14h3",
    ram: "M3 7h18v9H3zM7 16v3M11 16v3M15 16v3M7 10v3M11 10v3M15 10v3",
    disk: "M4 5h16v14H4zM4 14h16M16 16.5h.5",
    terminal: "M4 5h16v14H4zM7 10l3 2-3 2M12 15h5",
    search: "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4",
    folder: "M3 6h6l2 2h10v11H3z",
    link: "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
    plus: "M12 5v14M5 12h14",
    trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13",
    eye: "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
    save: "M5 4h11l3 3v13H5zM8 4v5h7V4M8 20v-6h8v6",
    send: "M21 3 10 14M21 3l-7 18-4-7-7-4z",
    gear: "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 2v3M12 19v3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1 7 17M17 7l2.1-2.1",
    logout: "M15 4h4v16h-4M10 8l-4 4 4 4M6 12h10",
    server: "M4 4h16v6H4zM4 14h16v6H4zM8 7h.5M8 17h.5M12 7h5M12 17h5",
  } as const;
  export type IconName = keyof typeof paths;
</script>

<script lang="ts">
  let { name, size = 16, stroke = 1.8 }: { name: IconName; size?: number; stroke?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width={stroke}
  stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  <path d={paths[name]} />
</svg>
