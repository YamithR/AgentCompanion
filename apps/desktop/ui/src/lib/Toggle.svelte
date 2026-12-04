<script lang="ts">
  let { checked = $bindable(false), label, disabled = false }: { checked?: boolean; label: string; disabled?: boolean } =
    $props();
</script>

<label class="toggle" title={label}>
  <input type="checkbox" role="switch" aria-label={label} bind:checked {disabled} />
  <span></span>
</label>
