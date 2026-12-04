<script lang="ts">
  import { onMount } from 'svelte';
  import L from 'leaflet';
  import 'leaflet/dist/leaflet.css';
  import { hasTauriBridge } from '../ipc';

  /**
   * Карта OSM. В интерактивном режиме клик/перетаскивание двигают маркер,
   * в режиме карточки — только показывает точку.
   */
  let {
    lat,
    lon,
    interactive = false,
    height = '180px',
    onpick,
  }: {
    lat: number;
    lon: number;
    interactive?: boolean;
    height?: string;
    onpick?: (lat: number, lon: number) => void;
  } = $props();

  let host = $state<HTMLDivElement | null>(null);
  let map: L.Map | null = null;
  let marker: L.Marker | null = null;

  const pin = L.divIcon({
    className: 'mm-map-pin',
    html: '<span></span>',
    iconSize: [26, 26],
    iconAnchor: [13, 13],
  });

  function markerLat(): number {
    return Number.isFinite(lat) && Math.abs(lat) <= 90 ? lat : 55.75;
  }

  function markerLon(): number {
    return Number.isFinite(lon) && Math.abs(lon) <= 180 ? lon : 37.61;
  }

  onMount(() => {
    const el = host;
    if (!el) return;

    map = L.map(el, {
      zoomControl: false,
      attributionControl: true,
      dragging: interactive,
      scrollWheelZoom: interactive,
      doubleClickZoom: interactive,
      touchZoom: interactive,
      boxZoom: false,
      keyboard: false,
    }).setView([markerLat(), markerLon()], 16);

    // OSM блокирует встраивание тайлов в вебе по referer, но в desktop работает.
    // CARTO теперь требует ключ, поэтому в вебе используем Esri.
    const desktop = hasTauriBridge();
    L.tileLayer(
      desktop
        ? 'https://tile.openstreetmap.org/{z}/{x}/{y}.png'
        : 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/{z}/{y}/{x}',
      desktop
        ? { maxZoom: 19, attribution: '&copy; OpenStreetMap' }
        : { maxZoom: 19, attribution: 'Tiles &copy; Esri' },
    ).addTo(map);

    marker = L.marker([markerLat(), markerLon()], {
      icon: pin,
      interactive: false,
      keyboard: false,
    }).addTo(map);

    if (interactive) {
      L.control.zoom({ position: 'bottomright' }).addTo(map);
      map.on('click', (event: L.LeafletMouseEvent) => {
        marker?.setLatLng(event.latlng);
        onpick?.(event.latlng.lat, event.latlng.lng);
      });
    }

    // Leaflet не знает про размеры, пока контейнер не показан или изменён.
    const observer = new ResizeObserver(() => map?.invalidateSize());
    observer.observe(el);
    const timer = window.setTimeout(() => map?.invalidateSize(), 60);

    return () => {
      window.clearTimeout(timer);
      observer.disconnect();
      map?.remove();
      map = null;
      marker = null;
    };
  });

  // Внешнее изменение координат: «Моё местоположение» или новое сообщение.
  $effect(() => {
    const nextLat = markerLat();
    const nextLon = markerLon();
    if (!map || !marker) return;
    const current = marker.getLatLng();
    if (Math.abs(current.lat - nextLat) > 1e-9 || Math.abs(current.lng - nextLon) > 1e-9) {
      marker.setLatLng([nextLat, nextLon]);
      map.setView([nextLat, nextLon], Math.max(map.getZoom(), 15));
    }
  });
</script>

<div class="mm-map" style:height bind:this={host}></div>

<style>
  .mm-map {
    width: 100%;
    border-radius: 12px;
    overflow: hidden;
    background: #171a22;
    z-index: 0;
  }

  /* Leaflet создаёт DOM вне компонента, поэтому стили глобальные. */
  :global(.mm-map-pin) {
    display: grid;
    place-items: center;
    background: transparent;
    border: none;
  }

  :global(.mm-map-pin span) {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: #5b8cff;
    border: 3px solid #fff;
    box-shadow:
      0 0 0 2px rgba(91, 140, 255, 0.35),
      0 4px 12px rgba(0, 0, 0, 0.45);
  }

  :global(.leaflet-container) {
    font: inherit;
    background: #171a22;
  }

  :global(.leaflet-control-attribution) {
    background: rgba(15, 17, 22, 0.72);
    color: #9aa3b2;
    font-size: 9px;
  }

  :global(.leaflet-control-attribution a) {
    color: #b9c4d6;
  }

  :global(.leaflet-bar a) {
    background: #1c2029;
    color: #e8eaf0;
    border-color: #2a2f3a;
  }

  :global(.leaflet-bar a:hover) {
    background: #262b36;
  }
</style>
