# The papers docs/theory.md rests on, as `nix build .#papers`: each as it was published
# (`<name>.pdf`), and its words (`<name>.txt`), which are quicker to search and to read
# again. They are named by content, so a citation is of these bytes and no others, and they
# are fetched from where their authors or a course put them: most may not be given out
# again, so none is in this repository.
{ pkgs }:
let
  papers = {
    build_systems = {
      # Mokhov, Mitchell and Peyton Jones, Build systems à la carte, 2018.
      url = "https://www.microsoft.com/en-us/research/uploads/prod/2018/03/build-systems.pdf";
      hash = "sha256-1sF1pIzJCMo/GF4ftGIOMnjFZVIYrGh9g9+n9AViTt4=";
    };
    authentication = {
      # Lampson, Abadi, Burrows and Wobber, Authentication in distributed systems, 1992.
      url = "https://bwlampson.site/45-AuthenticationTheoryAndPractice/Acrobat.pdf";
      hash = "sha256-2UrW6cX8YQI4Ars83idrc2yib0odiuAmwhrWLOltSFY=";
    };
    transaction_concept = {
      # Gray, The transaction concept: virtues and limitations, 1981.
      url = "https://www.cs.purdue.edu/homes/bb/cs542-06Spr-bb/TCVL-Gray-81.pdf";
      hash = "sha256-7XjNrHn2u3rKmgvmXYGU7801uCjb68wrN/jjwx7x6e8=";
    };
    crash_recovery = {
      # Lampson and Sturgis, Crash recovery in a distributed data storage system, 1979.
      url = "https://bwlampson.site/21-CrashRecovery/Acrobat.pdf";
      hash = "sha256-HQ0L+RRijU6g+oIF76/KJxOGinhZD8+iFPSsiUzBoQE=";
    };
    sagas = {
      # Garcia-Molina and Salem, Sagas, 1987.
      url = "https://www.cs.cornell.edu/andru/cs711/2002fa/reading/sagas.pdf";
      hash = "sha256-fUlkLUhxqFX8Luoq/oDR4tvA2F5rDxBFdlWi19xBKxo=";
    };
    end_to_end = {
      # Saltzer, Reed and Clark, End-to-end arguments in system design, 1984.
      url = "https://web.mit.edu/saltzer/www/publications/endtoend/endtoend.pdf";
      hash = "sha256-MgShpWLZ07croRLyDK3f00mR1uHjmTms5qPnwBZRl2g=";
    };
    chubby = {
      # Burrows, The Chubby lock service for loosely-coupled distributed systems, 2006.
      url = "https://static.googleusercontent.com/media/research.google.com/en//archive/chubby-osdi06.pdf";
      hash = "sha256-B0fISknTJ0SidE4vKVGwX7eggpzkSvsLcAgz6yuz7N0=";
    };
    calm = {
      # Hellerstein and Alvaro, Keeping CALM: when distributed consistency is easy, 2019.
      url = "https://arxiv.org/pdf/1901.01930v2";
      hash = "sha256-xaEhALnqML/GM1XHexDfee6pxDddwcqs5GJPLahvtn0=";
    };
    crash_only = {
      # Candea and Fox, Crash-only software, 2003.
      url = "https://www.usenix.org/legacy/events/hotos03/tech/full_papers/candea/candea.pdf";
      hash = "sha256-S1cc1cXn52RRFlvU/y3NCy+phBYeJsS0o1cxWnBI5yg=";
    };
  };
in
pkgs.runCommand "papers" { nativeBuildInputs = [ pkgs.poppler-utils ]; } (
  "mkdir $out\n"
  + pkgs.lib.concatStrings (
    pkgs.lib.mapAttrsToList (name: paper: ''
      cp ${pkgs.fetchurl (paper // { name = "${name}.pdf"; })} $out/${name}.pdf
      pdftotext $out/${name}.pdf $out/${name}.txt
    '') papers
  )
)
