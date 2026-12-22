import { mount } from 'svelte';
import './app.css';
import TextApp from './TextApp.svelte';

const target = document.getElementById('app');
if (!target) {
  throw new Error('Missing #app mount point');
}

mount(TextApp, { target });
