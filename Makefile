# Pictures for the documents: docs/img/*.d2 -> PNG. Needs d2.
# The PNGs are in git, so that GitHub shows them.
PNG := $(patsubst %.d2,%.png,$(wildcard docs/img/*.d2))

all: $(PNG)

%.png: %.d2
	d2 --pad 20 $< $@
	chmod 644 $@

clean:
	rm -f $(PNG)

.PHONY: all clean
