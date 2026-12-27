# Runs each target in every folder of SUBDIRS first, as Automake does.
# To build here as well, make all-local, check-local and so on do it.
TARGETS := all check install clean maintainer-clean

all:

define recurse
.PHONY: $(1) $(1)-local $(addprefix $(1)-in-,$(SUBDIRS))
$(1): $(1)-local
$(1)-local: $(addprefix $(1)-in-,$(SUBDIRS))
$(addprefix $(1)-in-,$(SUBDIRS)): $(1)-in-%:
	$$(MAKE) -C $$* $(1)
endef
$(foreach t,$(TARGETS),$(eval $(call recurse,$(t))))
