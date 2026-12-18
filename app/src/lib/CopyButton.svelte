<script lang="ts">
  import Icon from "./Icon.svelte";
  import { copyText } from "./copy";
  let { text, label = "Copiar" }: { text: string; label?: string } = $props();
  let done = $state(false);
  async function go() {
    if (await copyText(text)) {
      done = true;
      setTimeout(() => (done = false), 1400);
    }
  }
</script>

<button class="btn sm ghost" onclick={go} aria-label={label}>
  <Icon name={done ? "check" : "copy"} size={14} /> {done ? "Copiado" : label}
</button>
