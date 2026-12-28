import type { Metadata } from "next";
import Script from "next/script";
import { Inter, JetBrains_Mono } from "next/font/google";
import { AppShell } from "@/components/layout/app-shell";
import { DEFAULT_THEME, THEME_INIT_SCRIPT } from "@/lib/theme";
import "./globals.css";
import "@/styles/issues.css";

const inter = Inter({
  variable: "--font-inter",
  subsets: ["latin"],
  display: "swap",
});

const jetbrainsMono = JetBrains_Mono({
  variable: "--font-jetbrains",
  subsets: ["latin"],
  display: "swap",
});

export const metadata: Metadata = {
  title: "Shinobi — Dashboard de l'Architecte",
  description:
    "Makimono — Interface d'exploration sémantique du VCS Next-Gen SHINOBI. Recherche RAG, monitoring d'infrastructure, visualisation de code.",
  keywords: ["shinobi", "vcs", "rag", "semantic-search", "makimono"],
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html
      lang="fr"
      data-theme={DEFAULT_THEME}
      className={`${inter.variable} ${jetbrainsMono.variable} h-full antialiased`}
      // data-theme est réécrit avant hydratation par THEME_INIT_SCRIPT (Phase D3)
      suppressHydrationWarning
    >
      <body className="min-h-full flex">
        {/* Script CONSTANT (aucun contenu utilisateur/LLM) — évite le flash de thème. */}
        <Script id="shinobi-theme-init" strategy="beforeInteractive">
          {THEME_INIT_SCRIPT}
        </Script>
        <AppShell>{children}</AppShell>
      </body>
    </html>
  );
}
