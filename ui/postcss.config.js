// Every text size of the interface is multiplied by this factor. Only text grows: spacing and
// layout stay as they are, unlike the interface zoom setting.
const TEXT_SCALE = 1.1;

/** Scales literal font sizes, and the Tailwind `--text-*` sizes, in the generated CSS. */
const scaleText = () => ({
  postcssPlugin: 'rustatio-text-scale',
  OnceExit(root) {
    root.walkDecls(/^(font-size|--text-[a-z0-9]+)$/, decl => {
      decl.value = decl.value.replace(
        /^(\d*\.?\d+)(rem|px)$/,
        (_, size, unit) => `${Number((size * TEXT_SCALE).toFixed(4))}${unit}`
      );
    });
  },
});
scaleText.postcss = true;

export default {
  plugins: [(await import('@tailwindcss/postcss')).default(), scaleText()],
};
