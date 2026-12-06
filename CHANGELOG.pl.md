# Lista zmian

*[English version →](CHANGELOG.md)*

## 0.4.0 — jeszcze niewydana

### Nowe

- **Aktualizacje w aplikacji.** Ustawienia → Aktualizacje: sprawdzaj przy każdym uruchomieniu, tylko przypominaj (jak dotąd) albo nie sprawdzaj; POSMA raz pyta, co wybierasz. „Sprawdź teraz” działa w każdym trybie. Jedno okno pokazuje, co jest nowsze: samą POSMA każdemu, moduł tylko temu, kto go ma. Przy każdej pozycji widać, jak ważna jest aktualizacja (Udogodnienia, Wydajność, Ważna, Krytyczna), i notki każdej wersji, której jeszcze nie masz. „Zaktualizuj teraz” aktualizuje najpierw moduły, potem POSMA, która uruchamia się ponownie. Wersję można pominąć do wyjścia nowszej, poza Krytyczną, która wraca przy każdym uruchomieniu.
- **Moduły są pobierane.** Instalator zawiera już tylko rdzeń, profil systemu i brokera. Włączenie modułu pobiera jego najnowszą wersję, która działa z Twoją POSMA, wyłączenie kasuje go z dysku. Menedżer haseł, mapa dysków i edytor rozruchu najpierw pytają, czy usunąć też ich dane i ustawienia.
- **Moduły mają własne wersje.** Moduł może dostać poprawkę bez nowej wersji aplikacji. Moduł, który wymaga nowszej POSMA, mówi o tym i instaluje się po aktualizacji aplikacji.
- **Wszystko, co pobrane, jest sprawdzane.** POSMA czyta spis wersji podpisany kluczem POSMA i zatrzymuje plik tylko wtedy, gdy jego rozmiar i SHA-256 zgadzają się ze spisem. Pliki pochodzą z posma.pro, a gdy posma.pro nie odpowiada, z GitHuba. Na Windows i macOS nowa aplikacja jest dodatkowo sprawdzana podpisem; na Linuksie instaluje ją Twój menedżer pakietów (apt, dnf albo zypper) po jednym pytaniu o hasło.

### Zmiany

- **POSMA łączy się z internetem tylko po to, żeby sprawdzić aktualizacje, jeśli na to pozwolisz, i pobrać to, co włączysz.** Zapytanie pobiera dwa statyczne pliki i nie mówi nic o Tobie ani o Twoim systemie.
- **Pierwsze uruchomienie po aktualizacji z 0.3** pobiera naraz moduły włączone przed aktualizacją.

### Znane problemy

- Na Linuksie bez apt, dnf i zyppera (Arch i pochodne) POSMA zamiast aktualizować się sama otwiera stronę wydań.
- Instalatory nie są podpisane, więc Windows SmartScreen i macOS Gatekeeper ostrzegają przed pierwszym uruchomieniem.
- Funkcje dla Windows oraz aktualizacja na Windows i macOS nie były jeszcze uruchamiane na prawdziwym sprzęcie.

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
