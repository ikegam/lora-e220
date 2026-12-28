# *.d2 -> PNG. The PNGs are in git, so that GitHub shows them: a PC without d2
# keeps those.
PNG := $(patsubst %.d2,%.png,$(wildcard *.d2))

all: $(PNG)

ifneq ($(shell command -v d2),)
%.png: %.d2
	d2 --pad 20 $< $@
	chmod 644 $@
else
%.png: %.d2
	@echo "no d2 here: $@ stays as it is"
endif

check install clean:

maintainer-clean:
	rm -f $(PNG)

.PHONY: all check install clean maintainer-clean
