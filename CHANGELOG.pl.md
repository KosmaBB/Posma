# Lista zmian

*[English version →](CHANGELOG.md)*

## 0.4.0 — 2026-12-05

### Nowe

- **Moduły są pobierane.** Instalator zawiera już tylko rdzeń, profil systemu i brokera. Włączenie modułu w menedżerze modułów go pobiera, wyłączenie kasuje go z dysku. Menedżer haseł, mapa dysków i edytor rozruchu najpierw pytają, czy usunąć też ich dane i ustawienia. Moduł wybrany przy pierwszym uruchomieniu pobiera się przy pierwszym otwarciu.
- **Każdy pobrany moduł jest sprawdzany.** Pliki pochodzą z posma.pro, a gdy posma.pro nie odpowiada, z tego wydania na GitHubie. Aplikacja zatrzymuje plik tylko wtedy, gdy jego SHA-256 zgadza się z sumą wkompilowaną w tę wersję, więc uszkodzony albo podmieniony plik nigdy się nie uruchomi.

### Zmiany

- **POSMA łączy się z internetem tylko po to, żeby pobrać moduł**, który włączysz albo otworzysz. Nie wysyła niczego o Tobie ani o Twoim systemie; przypomnienie o aktualizacji nadal tylko otwiera stronę wydań w przeglądarce.
- **Po aktualizacji aplikacji moduły pobierają się ponownie** przy pierwszym otwarciu każdego z nich, bo moduł musi pasować do wersji aplikacji.

### Znane problemy

- Pierwsze otwarcie modułu wymaga połączenia z internetem.
- Instalatory nie są podpisane, więc Windows SmartScreen i macOS Gatekeeper ostrzegają przed pierwszym uruchomieniem.
- Funkcje dla Windows nie były jeszcze uruchamiane na prawdziwym sprzęcie z Windows.

## 0.3.1 — 2026-11-29

### Nowe

- **Przypomnienie o aktualizacji.** POSMA nadal nigdy nie łączy się z internetem. Co 30 dni (co 7 przy częstych przypomnieniach) przypomina, żeby sprawdzić nową wersję, a przycisk otwiera stronę wydań w przeglądarce. W Ustawieniach widać zainstalowaną wersję i ten sam przycisk.
- **Pierwsze uruchomienie.** Najpierw osobny ekran wyboru języka, potem wygląd i świat. Przy wyborze modułów są szybkie zestawy: wszystkie, po jednym na folder i te, które zwalniają miejsce.
- **WinSxS.** Magazyn składników na wykresie: rzeczywisty rozmiar, ile da się odzyskać, liczba pakietów do usunięcia, czy czyszczenie jest zalecane i kiedy było ostatnie. Po czyszczeniu magazyn jest sprawdzany ponownie i widać, ile miejsca zwolniono. Surowy raport DISM jest pod jednym kliknięciem.
- **winget.** Aplikacje aktualizują się po jednej. Pasek stanu pokazuje, która jest aktualizowana i ile zostało, a każda zaktualizowana od razu znika z listy.
- **Odinstalowywanie na Windows.** Programy pochodzą z tej samej listy, którą pokazują Ustawienia Windows, i są usuwane przez winget: zainstalowane dla wszystkich z uprawnieniami administratora, zainstalowane dla Twojego konta bez nich. Pozostałości są szukane w AppData, tylko w folderach nazwanych dokładnie jak program.
- **Resetowanie sejfu.** „Resetuj sejf” usuwa sejf i jego klucz, żeby założyć nowy, także z ekranu odblokowania, gdy nie pamiętasz PIN-u.
- **Pliki tymczasowe.** Zaznaczanie zbiorcze: wszystko, tylko bezpieczne kategorie, nic albo cała grupa. Gdy zaznaczenie obejmuje kategorie domyślnie pomijane, potwierdzenie wymienia je z nazwy.
- **Duplikaty.** W każdej grupie zostaw najnowszą kopię, najstarszą albo tę z najkrótszą ścieżką; przy wersjach najnowszą albo najstarszą. Wszystkie grupy albo żadna jednym kliknięciem. Przy każdej kopii widać datę modyfikacji.

### Znane problemy

- Instalatory nie są podpisane, więc Windows SmartScreen i macOS Gatekeeper ostrzegają przed pierwszym uruchomieniem.
- Nowe funkcje dla Windows nie były jeszcze uruchamiane na prawdziwym sprzęcie z Windows.

## 0.3.0 — 2026-11-26

Pierwsze wydanie testowe: instalatory dla Windows, macOS i Linuksa (.deb, .rpm).
